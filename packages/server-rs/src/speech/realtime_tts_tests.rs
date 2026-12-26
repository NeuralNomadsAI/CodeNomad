use super::*;
use crate::speech::{
    config::{DEFAULT_PROVIDER, DEFAULT_STT_MODEL, DEFAULT_TTS_FORMAT, DEFAULT_TTS_MODEL, NormalizedSpeechSettings},
    provider::{SynthesizeBody, TranscribeInput, synthesize_stream, transcribe},
};
use axum::{Json, Router, extract::Request, http::StatusCode as Status, response::IntoResponse, routing::any};
use base64::Engine as _;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::handshake::server::{Request as ServerRequest, Response as ServerResponse},
};

fn sample_settings(
    base_url: Option<String>,
    stt_model: &str,
    tts_model: &str,
    voice: &str,
) -> NormalizedSpeechSettings {
    NormalizedSpeechSettings {
        provider: DEFAULT_PROVIDER.into(),
        api_key: Some("sk-realtime-test".into()),
        base_url,
        stt_model: stt_model.into(),
        tts_model: tts_model.into(),
        tts_voice: voice.into(),
        tts_format: DEFAULT_TTS_FORMAT,
    }
}

async fn next_ws_json(ws: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>) -> Value {
    while let Some(Ok(msg)) = ws.next().await {
        if let WsMessage::Text(text) = msg {
            return serde_json::from_str(&text).unwrap();
        }
    }
    panic!("websocket closed before JSON message");
}

#[test]
fn detects_realtime_models_and_builds_ws_urls() {
    assert!(uses_realtime_tts(DEFAULT_TTS_MODEL));
    assert!(uses_realtime_tts("gpt-realtime-2.1-mini"));
    assert!(uses_realtime_tts("GPT-REALTIME-2.1"));
    assert!(!uses_realtime_tts("kokoro"));
    assert!(!uses_realtime_tts("tts-1"));

    let default_url = realtime_ws_url(None, DEFAULT_TTS_MODEL).unwrap();
    assert_eq!(default_url.as_str(), "wss://api.openai.com/v1/realtime?model=gpt-realtime-2.1-mini");

    let custom_url = realtime_ws_url(Some("http://127.0.0.1:8080/v1"), "gpt-realtime-2.1-mini").unwrap();
    assert_eq!(custom_url.as_str(), "ws://127.0.0.1:8080/v1/realtime?model=gpt-realtime-2.1-mini");
}

#[tokio::test]
async fn realtime_tts_streams_pcm_over_websocket_and_wraps_canonical_wav() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let pcm_a: [u8; 4] = [0x01, 0x02, 0x03, 0x04];
    let pcm_b: [u8; 4] = [0x05, 0x06, 0x07, 0x08];
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = accept_hdr_async(stream, |req: &ServerRequest, resp: ServerResponse| {
            assert_eq!(req.uri().path(), "/v1/realtime");
            assert_eq!(req.uri().query(), Some("model=gpt-realtime-2.1-mini"));
            assert_eq!(
                req.headers().get("authorization").and_then(|v| v.to_str().ok()),
                Some("Bearer sk-realtime-test")
            );
            Ok(resp)
        })
        .await
        .unwrap();

        ws.send(WsMessage::Text(json!({ "type": "session.created", "session": {} }).to_string().into())).await.unwrap();
        let update = next_ws_json(&mut ws).await;
        assert_eq!(update["type"], "session.update");
        assert_eq!(update["session"]["type"], "realtime");
        assert_eq!(update["session"]["output_modalities"], json!(["audio"]));
        assert_eq!(update["session"]["audio"]["output"]["voice"], "coral");
        assert_eq!(update["session"]["audio"]["output"]["format"], json!({ "type": "audio/pcm", "rate": 24000 }));
        ws.send(WsMessage::Text(json!({ "type": "session.updated", "session": {} }).to_string().into())).await.unwrap();

        let item = next_ws_json(&mut ws).await;
        assert_eq!(item["type"], "conversation.item.create");
        assert_eq!(item["item"]["content"][0]["type"], "input_text");
        assert_eq!(item["item"]["content"][0]["text"], "Hello realtime");
        let resp = next_ws_json(&mut ws).await;
        assert_eq!(resp["type"], "response.create");
        assert_eq!(resp["response"]["output_modalities"], json!(["audio"]));

        let b64 = base64::engine::general_purpose::STANDARD;
        ws.send(WsMessage::Text(
            json!({ "type": "response.output_audio.delta", "delta": b64.encode(pcm_a) }).to_string().into(),
        ))
        .await
        .unwrap();
        ws.send(WsMessage::Ping(vec![1, 2].into())).await.unwrap();
        ws.send(WsMessage::Text(
            json!({ "type": "response.output_audio.delta", "delta": b64.encode(pcm_b) }).to_string().into(),
        ))
        .await
        .unwrap();
        ws.send(WsMessage::Text(
            json!({ "type": "response.done", "response": { "status": "completed" } }).to_string().into(),
        ))
        .await
        .unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
    });

    let settings = sample_settings(Some(format!("http://{addr}/v1")), DEFAULT_STT_MODEL, DEFAULT_TTS_MODEL, "coral");
    let cancel = CancellationToken::new();
    let res = synthesize_stream(
        &settings,
        SynthesizeInput { text: "Hello realtime".into(), format: None, live: false },
        &cancel,
    )
    .await
    .unwrap();
    assert_eq!(res.mime_type, "audio/wav");
    let SynthesizeBody::Buffered(wav) = res.body else {
        panic!("expected buffered WAV from realtime TTS");
    };
    assert_eq!(wav.len(), 44 + 8);
    assert_eq!(&wav[0..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 44);
    assert_eq!(&wav[8..16], b"WAVEfmt ");
    assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 24_000);
    assert_eq!(&wav[36..40], b"data");
    assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 8);
    assert_eq!(&wav[44..], &[1, 2, 3, 4, 5, 6, 7, 8]);
    server.await.unwrap();
}

#[tokio::test]
async fn live_synthesis_hands_over_audio_before_the_text_is_finished() {
    for status in ["completed", "failed"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let heard = Arc::new(tokio::sync::Notify::new());
        let heard_srv = Arc::clone(&heard);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let delta = json!({
                "type": "response.output_audio.delta",
                "delta": base64::engine::general_purpose::STANDARD.encode([1u8, 2]),
            });
            ws.send(WsMessage::Text(json!({ "type": "session.created" }).to_string().into())).await.unwrap();
            let _ = next_ws_json(&mut ws).await;
            ws.send(WsMessage::Text(json!({ "type": "session.updated" }).to_string().into())).await.unwrap();
            let _ = next_ws_json(&mut ws).await;
            let _ = next_ws_json(&mut ws).await;
            ws.send(WsMessage::Text(delta.to_string().into())).await.unwrap();
            // The text ends only once its beginning was handed over.
            heard_srv.notified().await;
            let done = json!({ "type": "response.done", "response": { "status": status } });
            ws.send(WsMessage::Text(done.to_string().into())).await.unwrap();
        });
        let settings =
            sample_settings(Some(format!("http://{addr}/v1")), DEFAULT_STT_MODEL, DEFAULT_TTS_MODEL, "alloy");
        let cancel = CancellationToken::new();
        let input = SynthesizeInput { text: "Test".into(), format: None, live: true };
        let res = synthesize_stream(&settings, input, &cancel).await.unwrap();
        assert_eq!(res.mime_type, "audio/pcm;rate=24000");
        let SynthesizeBody::Live(mut audio) = res.body else {
            panic!("expected live audio");
        };
        let first = tokio::time::timeout(Duration::from_secs(5), audio.next(&cancel)).await.unwrap();
        assert_eq!(first.unwrap(), Some(vec![1, 2]));
        heard.notify_one();
        let end = audio.next(&cancel).await;
        assert_eq!(matches!(end, Ok(None)), status == "completed");
        server.await.unwrap();
    }
}

#[tokio::test]
async fn realtime_tts_rejects_upstream_errors_empty_audio_and_honors_cancellation() {
    for mode in ["error", "failed", "incomplete", "empty"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            ws.send(WsMessage::Text(json!({ "type": "session.created" }).to_string().into())).await.unwrap();
            let _ = next_ws_json(&mut ws).await;
            ws.send(WsMessage::Text(json!({ "type": "session.updated" }).to_string().into())).await.unwrap();
            let _ = next_ws_json(&mut ws).await;
            let _ = next_ws_json(&mut ws).await;
            if mode == "incomplete" {
                let b64 = base64::engine::general_purpose::STANDARD;
                ws.send(WsMessage::Text(
                    json!({ "type": "response.output_audio.delta", "delta": b64.encode([1u8, 2, 3, 4]) })
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            }
            let reply = match mode {
                "error" => json!({ "type": "error", "error": { "message": "sk-realtime-test rejected" } }),
                "failed" => json!({ "type": "response.done", "response": { "status": "failed" } }),
                "incomplete" => json!({ "type": "response.done", "response": { "status": "incomplete" } }),
                _ => json!({ "type": "response.done", "response": { "status": "completed" } }),
            };
            ws.send(WsMessage::Text(reply.to_string().into())).await.unwrap();
        });
        let settings =
            sample_settings(Some(format!("http://{addr}/v1")), DEFAULT_STT_MODEL, DEFAULT_TTS_MODEL, "alloy");
        let err = synthesize_stream(
            &settings,
            SynthesizeInput { text: "Test".into(), format: None, live: false },
            &CancellationToken::new(),
        )
        .await
        .err()
        .unwrap();
        assert!(matches!(err, ProviderError::Upstream), "mode {mode} expected Upstream");
        server.await.unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let entered_srv = Arc::clone(&entered);
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        entered_srv.notify_one();
        let _ = tokio::time::timeout(Duration::from_secs(5), ws.next()).await;
    });
    let settings = sample_settings(Some(format!("http://{addr}/v1")), DEFAULT_STT_MODEL, DEFAULT_TTS_MODEL, "alloy");
    let cancel = CancellationToken::new();
    let cancel_bg = cancel.clone();
    tokio::spawn(async move {
        entered.notified().await;
        cancel_bg.cancel();
    });
    let err =
        synthesize_stream(&settings, SynthesizeInput { text: "Cancel".into(), format: None, live: false }, &cancel)
            .await
            .err()
            .unwrap();
    assert!(matches!(err, ProviderError::Cancelled));
    server.await.unwrap();
}

#[tokio::test]
async fn gpt_transcribe_uses_languages_array_and_parses_detected_languages() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_srv = Arc::clone(&seen);
    let router = Router::new().fallback(any(move |req: Request| {
        let seen = Arc::clone(&seen_srv);
        async move {
            assert_eq!(req.uri().path(), "/v1/audio/transcriptions");
            let raw = axum::body::to_bytes(req.into_body(), 1024 * 1024).await.unwrap();
            seen.lock().unwrap().push(String::from_utf8_lossy(&raw).into_owned());
            (Status::OK, Json(json!({ "text": "bonjour", "languages": [{ "code": "fr" }] }))).into_response()
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let settings = sample_settings(Some(format!("http://{addr}/v1")), DEFAULT_STT_MODEL, DEFAULT_TTS_MODEL, "alloy");
    let out = transcribe(
        &settings,
        TranscribeInput {
            audio: vec![1, 2, 3, 4],
            mime_type: "audio/wav".into(),
            filename: None,
            language: Some("en".into()),
            prompt: Some("CodeNomad".into()),
        },
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(out["text"], "bonjour");
    assert_eq!(out["language"], "fr");
    let bodies = seen.lock().unwrap();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].contains("name=\"model\"\r\n\r\ngpt-transcribe"));
    assert!(bodies[0].contains("name=\"languages[]\"\r\n\r\nen"));
    assert!(!bodies[0].contains("name=\"language\""));
    assert!(!bodies[0].contains("verbose_json"));
    server.abort();
}
