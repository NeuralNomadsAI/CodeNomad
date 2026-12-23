//! Live dictation and finished recordings against a fake `gpt-live-transcribe` provider.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio::net::TcpStream;
use tokio_tungstenite::WebSocketStream;

use super::*;

type Provider = WebSocketStream<TcpStream>;
type Client = WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

fn harness(label: &str, base_url: std::net::SocketAddr) -> LiveHarness {
    LiveHarness::new(
        label,
        &format!(
            "server:\n  speech:\n    apiKey: sk-dictation\n    baseUrl: http://{base_url}/v1\n    sttModel: gpt-live-transcribe\n  voiceConversation:\n    geminiLive:\n      apiKey: sk-gem\n      model: fixture-model\n"
        ),
    )
}

/// Accepts one transcription session and acknowledges its configuration.
async fn accept(listener: &TcpListener) -> Provider {
    let (stream, _) = listener.accept().await.unwrap();
    let mut ws = accept_hdr_async(stream, |req: &ServerRequest, resp: ServerResponse| {
        assert_eq!(req.uri().path(), "/v1/realtime");
        assert_eq!(req.uri().query(), Some("intent=transcription"));
        assert_eq!(req.headers()["authorization"], "Bearer sk-dictation");
        Ok(resp)
    })
    .await
    .unwrap();
    let update = next_json(&mut ws).await;
    assert_eq!(update["session"]["type"], "transcription");
    let input = &update["session"]["audio"]["input"];
    assert_eq!(input["format"], json!({ "type": "audio/pcm", "rate": 24000 }));
    assert_eq!(input["transcription"]["model"], "gpt-live-transcribe");
    assert_eq!(input["turn_detection"], Value::Null);
    say(&mut ws, json!({ "type": "session.updated" })).await;
    ws
}

async fn say<S>(ws: &mut S, value: Value)
where
    S: futures_util::Sink<WsMessage> + Unpin,
    S::Error: std::fmt::Debug,
{
    ws.send(WsMessage::Text(value.to_string().into())).await.unwrap();
}

async fn words(ws: &mut Provider, kind: &str, key: &str, text: &str) {
    let kind = format!("conversation.item.input_audio_transcription.{kind}");
    say(ws, json!({ "type": kind, "item_id": "item_1", key: text })).await;
}

/// 200 ms of 8 kHz audio, which the provider must receive at 24 kHz.
const CAPTURED: [u8; 3200] = [0; 3200];
const RESAMPLED: usize = (CAPTURED.len() / 2 - 1) * 3 * 2;

async fn appended(ws: &mut Provider) -> usize {
    let append = next_json(ws).await;
    assert_eq!(append["type"], "input_audio_buffer.append");
    STANDARD.decode(append["audio"].as_str().unwrap()).unwrap().len()
}

async fn open(addr: std::net::SocketAddr, query: &str) -> Client {
    let url = format!("ws://{addr}/api/speech/conversation/live?engine={query}");
    connect_async(ws_request(&url, Some(&format!("http://{addr}")))).await.unwrap().0
}

/// Starts a dictation and sends the captured audio, returning both ends once the provider has it.
async fn dictate(listener: &TcpListener, addr: std::net::SocketAddr) -> (Client, Provider) {
    let mut client = open(addr, "dictation").await;
    say(&mut client, json!({ "type": "start", "sampleRate": 8000 })).await;
    let mut provider = accept(listener).await;
    assert_eq!(next_json(&mut client).await, json!({ "type": "ready" }));
    say(&mut client, json!({ "type": "audio", "pcm": STANDARD.encode(CAPTURED) })).await;
    assert_eq!(appended(&mut provider).await, RESAMPLED);
    (client, provider)
}

#[tokio::test]
async fn a_dictation_shows_partial_then_final_text_beside_a_running_call() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h = harness("dictation-final", listener.local_addr().unwrap());
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let mut call = open(addr, "gemini-live").await;
    let (mut client, mut provider) = dictate(&listener, addr).await;

    for (delta, whole) in [("Bon", "Bon"), ("jour", "Bonjour")] {
        words(&mut provider, "delta", "delta", delta).await;
        assert_eq!(next_json(&mut client).await, json!({ "type": "partial", "text": whole }));
    }
    say(&mut client, json!({ "type": "audio-end" })).await;
    assert_eq!(next_json(&mut provider).await["type"], "input_audio_buffer.commit");
    words(&mut provider, "completed", "transcript", "Bonjour.").await;
    assert_eq!(next_json(&mut client).await, json!({ "type": "final", "text": "Bonjour." }));
    assert_eq!(next_close(&mut client).await, (1000, "stopped".into()));

    // The same user's call is still theirs: it ends because they stop it, not as `busy`.
    say(&mut call, json!({ "type": "stop" })).await;
    assert_eq!(next_close(&mut call).await, (1000, "stopped".into()));
    server.abort();
}

#[tokio::test]
async fn a_cancelled_dictation_is_never_committed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h = harness("dictation-cancel", listener.local_addr().unwrap());
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let (mut client, mut provider) = dictate(&listener, addr).await;

    say(&mut client, json!({ "type": "stop" })).await;
    assert_eq!(next_close(&mut client).await, (1000, "stopped".into()));
    let after = tokio::time::timeout(Duration::from_secs(5), provider.next()).await.unwrap();
    assert!(!matches!(after, Some(Ok(WsMessage::Text(_)))), "the provider was asked for a transcript: {after:?}");
    server.abort();
}

#[tokio::test]
async fn a_provider_error_ends_the_dictation() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h = harness("dictation-error", listener.local_addr().unwrap());
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let (mut client, mut provider) = dictate(&listener, addr).await;

    say(&mut provider, json!({ "type": "error", "error": { "message": "quota" } })).await;
    assert_eq!(next_close(&mut client).await, (4000, "provider-error".into()));
    server.abort();
}

#[tokio::test]
async fn a_finished_recording_goes_through_a_live_session() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h = harness("dictation-file", listener.local_addr().unwrap());
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let provider = tokio::spawn(async move {
        let mut ws = accept(&listener).await;
        assert_eq!(appended(&mut ws).await, RESAMPLED);
        assert_eq!(next_json(&mut ws).await["type"], "input_audio_buffer.commit");
        words(&mut ws, "delta", "delta", "Bon").await;
        words(&mut ws, "completed", "transcript", "Bonjour.").await;
    });
    let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data".to_vec();
    wav.extend_from_slice(&(CAPTURED.len() as u32).to_le_bytes());
    wav.extend_from_slice(&CAPTURED);

    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://{addr}/api/speech/transcribe"))
        .json(&json!({ "audioBase64": STANDARD.encode(wav), "mimeType": "audio/wav" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::OK);
    assert_eq!(response.json::<Value>().await.unwrap()["text"], "Bonjour.");
    provider.await.unwrap();
    server.abort();
}

#[tokio::test]
async fn a_recording_the_server_cannot_decode_goes_to_the_file_endpoint() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h = harness("dictation-webm", listener.local_addr().unwrap());
    let upstream = axum::Router::new().fallback(axum::routing::any(|body: String| async move {
        assert!(body.contains("name=\"model\"\r\n\r\ngpt-transcribe\r\n"));
        axum::Json(json!({ "text": "from the file endpoint" }))
    }));
    let provider = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let (addr, server) = h.serve(CancellationToken::new()).await;

    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("http://{addr}/api/speech/transcribe"))
        .json(&json!({ "audioBase64": STANDARD.encode(b"webm"), "mimeType": "audio/webm" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.json::<Value>().await.unwrap()["text"], "from the file endpoint");
    server.abort();
    provider.abort();
}
