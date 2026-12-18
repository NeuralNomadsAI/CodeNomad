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
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::{DropSignal, Harness, test_client};

type StallHook = Arc<Mutex<Option<(Arc<Notify>, Arc<Notify>)>>>;

#[tokio::test]
async fn audit_prefs_missing_transcript_is_not_silence() {
    for (body, expected) in [
        (json!({"error": "model unavailable"}), Status::BAD_GATEWAY),
        (json!({"text": 42}), Status::BAD_GATEWAY),
        (json!({"text": ""}), Status::OK),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let upstream = Router::new().fallback(any(move || async move { Json(body) }));
        let provider = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
        let h = Harness::new(
            "speech-missing-text",
            Some(&format!("server:\n  speech:\n    apiKey: fixture-key\n    baseUrl: http://{addr}/v1\n")),
            false,
        );
        let (base, server) = h.serve_local(CancellationToken::new()).await;
        let response = test_client()
            .post(format!("{base}/api/speech/transcribe"))
            .json(&json!({"audioBase64": "AAA=", "mimeType": "audio/wav"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
        if expected == Status::OK {
            assert_eq!(response.json::<Value>().await.unwrap()["text"], "");
        }
        server.abort();
        provider.abort();
    }
}

#[tokio::test]
async fn transcribe_handles_multipart_fallback_validation_redaction_and_cancellation() {
    let secret = "speech-credential-sentinel-not-a-real-key";
    let bodies: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let mode: Arc<Mutex<&'static str>> = Arc::new(Mutex::new("fallback"));
    let stall: StallHook = Arc::new(Mutex::new(None));
    let disconnect_dropped: Arc<Mutex<Option<Arc<Notify>>>> = Arc::new(Mutex::new(None));
    let calls = Arc::new(AtomicUsize::new(0));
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

    let b_ref = bodies.clone();
    let m_ref = mode.clone();
    let s_ref = stall.clone();
    let d_ref = disconnect_dropped.clone();
    let c_ref = calls.clone();
    let redirect_target = format!("http://{redirect_addr}/steal");
    let upstream_router = Router::new().fallback(any(move |req: Request| {
        let bodies = b_ref.clone();
        let mode = m_ref.clone();
        let stall = s_ref.clone();
        let disconnect_dropped = d_ref.clone();
        let calls = c_ref.clone();
        let redirect_target = redirect_target.clone();
        async move {
            assert_eq!(req.uri().path(), "/v1/audio/transcriptions");
            let auth = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
            assert_eq!(auth, format!("Bearer {secret}"));
            let raw = axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024).await.unwrap();
            let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
            bodies.lock().unwrap().push(raw.to_vec());
            let cur_mode = *mode.lock().unwrap();
            if cur_mode == "url_safe_ok" {
                return (Status::OK, Json(json!({"text": "urlsafe"}))).into_response();
            }
            if cur_mode == "redirect" {
                return Response::builder()
                    .status(Status::TEMPORARY_REDIRECT)
                    .header(header::LOCATION, redirect_target)
                    .body(Body::empty())
                    .unwrap();
            }
            if cur_mode == "stall" {
                let _drop_guard = DropSignal(disconnect_dropped.lock().unwrap().clone());
                let hook = stall.lock().unwrap().clone();
                if let Some((entered, release)) = hook {
                    entered.notify_one();
                    release.notified().await;
                }
                return Status::OK.into_response();
            }
            if cur_mode == "echo_secret" {
                return (Status::FORBIDDEN, format!("Invalid credentials: {auth}")).into_response();
            }
            match n {
                1 => (Status::BAD_REQUEST, Json(json!({"error": {"message": "Unsupported response format"}})))
                    .into_response(),
                2 => (
                    Status::OK,
                    Json(json!({
                        "text": "transcript",
                        "language": "en",
                        "duration": 1.25,
                        "segments": [{"start": 0.1, "end": 1.2, "text": "transcript"}]
                    })),
                )
                    .into_response(),
                3 => (Status::SERVICE_UNAVAILABLE, Json(json!({"error": {"message": "Provider overloaded"}})))
                    .into_response(),
                _ => (Status::BAD_REQUEST, Json(json!({"error": {"message": "Provider rejected the request"}})))
                    .into_response(),
            }
        }
    }));
    let up_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let up_addr = up_listener.local_addr().unwrap();
    let up_task = tokio::spawn(async move { axum::serve(up_listener, upstream_router).await.unwrap() });

    let h = Harness::new(
        "speech-stt",
        Some(&format!(
            "server:\n  speech:\n    apiKey: {secret}\n    baseUrl: http://{up_addr}/v1\n    sttModel: test-transcriber\n"
        )),
        false,
    );
    let cancel = CancellationToken::new();
    let (base, server) = h.serve_local(cancel.clone()).await;
    let client = test_client();

    // 1. Format rejection falls back once without response_format; 503 and unrelated 400 are NOT retried.
    let res = client
        .post(format!("{base}/api/speech/transcribe"))
        .json(&json!({"audioBase64": "YXVkaW8=", "mimeType": "audio/mp4"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), Status::OK);
    let json_res: Value = res.json().await.unwrap();
    assert_eq!(json_res["text"], "transcript");
    assert_eq!(json_res["language"], "en");
    assert_eq!(json_res["durationMs"], 1250);
    assert_eq!(json_res["segments"][0]["startMs"], 100);
    assert_eq!(json_res["segments"][0]["endMs"], 1200);
    {
        let recorded = bodies.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        let first = String::from_utf8_lossy(&recorded[0]);
        let second = String::from_utf8_lossy(&recorded[1]);
        assert!(first.contains("verbose_json"));
        assert!(!second.contains("response_format"));
        for body in [&first, &second] {
            assert!(body.contains("filename=\"prompt-input.m4a\"\r\nContent-Type: audio/mp4"), "{body}");
        }
    }
    assert_eq!(
        client
            .post(format!("{base}/api/speech/transcribe"))
            .json(&json!({"audioBase64": "YXVkaW8=", "mimeType": "audio/mp4"}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::BAD_GATEWAY
    );
    assert_eq!(
        client
            .post(format!("{base}/api/speech/transcribe"))
            .json(&json!({"audioBase64": "YXVkaW8=", "mimeType": "audio/mp4"}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::BAD_GATEWAY
    );
    assert_eq!(calls.load(Ordering::SeqCst), 4);

    // 1b. URL-safe Base64 (without padding) decodes identically to Node Buffer.from(..., "base64").
    *mode.lock().unwrap() = "url_safe_ok";
    let urlsafe_res = client
        .post(format!("{base}/api/speech/transcribe"))
        .json(&json!({"audioBase64": "---_", "mimeType": "audio/wav"}))
        .send()
        .await
        .unwrap();
    assert_eq!(urlsafe_res.status(), Status::OK);
    assert_eq!(urlsafe_res.json::<Value>().await.unwrap()["text"], "urlsafe");
    assert!(
        bodies.lock().unwrap().last().unwrap().windows(3).any(|w| w == [0xfb, 0xef, 0xbf]),
        "URL-safe base64 payload bytes must match decoded audio"
    );

    // 1c. Cross-origin redirect returns 502 and never follows/leaks Authorization to another origin.
    *mode.lock().unwrap() = "redirect";
    assert_eq!(
        client
            .post(format!("{base}/api/speech/transcribe"))
            .json(&json!({"audioBase64": "AAA=", "mimeType": "audio/wav"}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::BAD_GATEWAY
    );
    assert_eq!(redirect_hits.load(Ordering::SeqCst), 0, "cross-origin redirect must not be followed");

    // 2. Upstream credential echo is redacted from 502 response body.
    *mode.lock().unwrap() = "echo_secret";
    let err_res = client
        .post(format!("{base}/api/speech/transcribe"))
        .json(&json!({"audioBase64": "AAA=", "mimeType": "audio/wav"}))
        .send()
        .await
        .unwrap();
    assert_eq!(err_res.status(), Status::BAD_GATEWAY);
    let err_text = err_res.text().await.unwrap();
    assert!(!err_text.contains(secret), "502 response leaked secret: {err_text}");

    // 3. Validation (empty fields, control chars in mimeType, invalid base64, >1 MiB body limit).
    for payload in [
        json!({}),
        json!({"audioBase64": "", "mimeType": "audio/wav"}),
        json!({"audioBase64": "AAA=", "mimeType": "audio/wav\r\nX-Injected: 1"}),
        json!({"audioBase64": "!!!not-base64!!!", "mimeType": "audio/wav"}),
    ] {
        assert_eq!(
            client.post(format!("{base}/api/speech/transcribe")).json(&payload).send().await.unwrap().status(),
            Status::BAD_REQUEST,
            "payload {payload}"
        );
    }
    let big = "A".repeat(1024 * 1024 + 64);
    assert_eq!(
        client
            .post(format!("{base}/api/speech/transcribe"))
            .json(&json!({"audioBase64": big, "mimeType": "audio/wav"}))
            .send()
            .await
            .unwrap()
            .status(),
        Status::PAYLOAD_TOO_LARGE
    );

    // 4. Unconfigured provider returns 503 with exact reference message.
    let h_unconf = Harness::new("speech-stt-unconf", Some("server:\n  speech: {}\n"), false);
    let (unconf_base, unconf_server) = h_unconf.serve_local(CancellationToken::new()).await;
    let unconf_res = client
        .post(format!("{unconf_base}/api/speech/transcribe"))
        .json(&json!({"audioBase64": "AAA=", "mimeType": "audio/wav"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unconf_res.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(
        unconf_res.json::<Value>().await.unwrap()["error"],
        "Speech provider is not configured. Add an API key in Speech settings."
    );
    unconf_server.abort();

    // 5a. Client HTTP disconnect aborts the in-flight upstream STT request promptly without retrying.
    *mode.lock().unwrap() = "stall";
    let calls_before_dc = calls.load(Ordering::SeqCst);
    let (dc_entered, dc_release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    let dc_dropped = Arc::new(Notify::new());
    *stall.lock().unwrap() = Some((dc_entered.clone(), dc_release.clone()));
    *disconnect_dropped.lock().unwrap() = Some(dc_dropped.clone());
    let dc_client = client.clone();
    let dc_url = format!("{base}/api/speech/transcribe");
    let dc_task = tokio::spawn(async move {
        let _ = dc_client.post(dc_url).json(&json!({"audioBase64": "YXVkaW8=", "mimeType": "audio/mp4"})).send().await;
    });
    tokio::time::timeout(Duration::from_secs(10), dc_entered.notified()).await.unwrap();
    dc_task.abort();
    tokio::time::timeout(Duration::from_secs(10), dc_dropped.notified()).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), calls_before_dc + 1, "disconnected transcribe must not retry");
    *disconnect_dropped.lock().unwrap() = None;

    // 5b. Principal revocation aborts in-flight transcribe immediately with 401 and no retry.
    let calls_before = calls.load(Ordering::SeqCst);
    let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
    *stall.lock().unwrap() = Some((entered.clone(), release.clone()));
    let req_client = client.clone();
    let req_url = format!("{base}/api/speech/transcribe");
    let mut req_task = tokio::spawn(async move {
        req_client
            .post(req_url)
            .json(&json!({"audioBase64": "YXVkaW8=", "mimeType": "audio/mp4"}))
            .send()
            .await
            .unwrap()
    });
    tokio::select! {
        res = &mut req_task => panic!("transcribe exited before upstream stall: {res:?}"),
        waited = tokio::time::timeout(Duration::from_secs(10), entered.notified()) => {
            waited.expect("timed out waiting for upstream transcribe stall");
        }
    }
    cancel.cancel();
    let resp = tokio::time::timeout(Duration::from_secs(10), req_task).await.unwrap().unwrap();
    assert_eq!(resp.status(), Status::UNAUTHORIZED);
    assert_eq!(calls.load(Ordering::SeqCst), calls_before + 1, "cancelled transcribe must not retry");
    release.notify_waiters();

    server.abort();
    up_task.abort();
    redirect_task.abort();
}
