//! Parity tests for `/api/speech/conversation/live` WebSocket gateway:
//! Gemini Live + OpenAI Realtime handshakes, tool calls, truncation, cancel race,
//! busy/unconfigured close codes, secret redaction, origin/protocol guards, revocation, and remote admission.
mod call_updates;
mod dictation;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension,
    extract::{Request, State},
    http::{StatusCode as Status, header},
    middleware::from_fn_with_state,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    accept_hdr_async, connect_async,
    tungstenite::{
        Message as WsMessage,
        client::IntoClientRequest,
        handshake::server::{Request as ServerRequest, Response as ServerResponse},
    },
};
use tokio_util::sync::CancellationToken;

use crate::{
    App, Shared,
    auth::{Principal, devices, remote, tls},
    opencode::Native,
    settings::{Settings, document::Location},
    speech::{self, live::TestOverrides},
};

struct LiveHarness {
    dir: PathBuf,
    app: Shared,
}

impl Drop for LiveHarness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl LiveHarness {
    fn new(label: &str, config_yaml: &str) -> Self {
        let dir = crate::shared::test_dir(label);
        let config_path = dir.join("config.yaml");
        std::fs::write(&config_path, config_yaml).unwrap();
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = Settings::new(Location::resolve(config_path.to_str().unwrap()));
        settings.set_desktop_voice_env_for_test(None, "stable".into());
        settings.set_speech_env_for_test(None, None);
        let dev = devices::open_for_test(&dir, "https://10.0.0.5:9898".into(), vec!["https://10.0.0.5:9898".into()]);
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            Native::connect("opencode").unwrap(),
            PathBuf::new(),
            Some(dev),
            crate::files::watch::Watches::new(tx),
        ));
        Self { dir, app }
    }

    async fn serve(&self, cancel: CancellationToken) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
        let router = speech::routes()
            .layer(axum::middleware::from_fn(move |mut req: Request, next: axum::middleware::Next| {
                let c = cancel.clone();
                async move {
                    req.extensions_mut().insert(Principal(c));
                    next.run(req).await
                }
            }))
            .with_state(self.app.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (addr, task)
    }
}

fn ws_request(url: &str, origin: Option<&str>) -> tokio_tungstenite::tungstenite::http::Request<()> {
    let mut req = url.into_client_request().unwrap();
    if let Some(o) = origin {
        req.headers_mut().insert(header::ORIGIN, o.parse().unwrap());
    }
    req
}

fn sample_start() -> Value {
    json!({
        "type": "start",
        "context": {
            "project": "codenomad",
            "branch": "main",
            "worktree": "/repo",
            "title": "Test session",
            "status": "idle"
        }
    })
}

async fn next_json<S>(ws: &mut S) -> Value
where
    S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap() {
            WsMessage::Text(t) => return serde_json::from_str(&t).unwrap(),
            WsMessage::Ping(_) | WsMessage::Pong(_) => continue,
            other => panic!("expected text message, got {other:?}"),
        }
    }
}

async fn next_close<S>(ws: &mut S) -> (u16, String)
where
    S: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap() {
            Some(Ok(WsMessage::Close(Some(frame)))) => return (frame.code.into(), frame.reason.to_string()),
            Some(Ok(WsMessage::Text(_))) => continue,
            Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => continue,
            other => panic!("expected close frame, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn audit_prefs_direct_https_voice_survives_upgrade() {
    let h = LiveHarness::new(
        "voice-direct-https",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: fixture-model\n",
    );
    let origin = "https://10.0.0.5:9898";
    let mut listener = tls::Listener::open(
        tls::Settings {
            bind: crate::host::Bind { ip: [127, 0, 0, 1].into(), port: 0, fallback: false },
            name: "127.0.0.1".into(),
            dir: h.dir.join("tls"),
            files: Default::default(),
            sans: String::new(),
        },
        &[],
    )
    .await
    .unwrap();
    // Serve the fixture's direct device origin over loopback, without a proxy alias.
    listener.origins = Arc::from([origin.to_owned()]);
    let base = listener.origin.clone();
    let router = crate::auth::remote_routes()
        .merge(speech::routes())
        .layer(from_fn_with_state((h.app.clone(), None), remote::admit))
        .with_state(h.app.clone());
    let server = tokio::spawn(listener.serve(router, CancellationToken::new()));
    let ca = std::fs::read(h.dir.join("tls/ca-cert.pem")).unwrap();
    let http = reqwest::Client::builder()
        .no_proxy()
        .add_root_certificate(reqwest::Certificate::from_pem(&ca).unwrap())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let issued = devices::issue(State(h.app.clone()), json!({"origin": origin}).to_string().into()).await;
    let link: Value = serde_json::from_slice(&axum::body::to_bytes(issued.into_body(), 4096).await.unwrap()).unwrap();
    let code = link["url"].as_str().unwrap().split_once('#').unwrap().1;
    let paired = http
        .post(format!("{base}/api/remote-control/pair"))
        .header(header::HOST, "10.0.0.5:9898")
        .header(header::ORIGIN, origin)
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), Status::OK);
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap();
    let response = http
        .get(format!("{base}/api/speech/conversation/live?engine=gemini-live"))
        .header(header::HOST, "10.0.0.5:9898")
        .header(header::ORIGIN, origin)
        .header(header::COOKIE, cookie)
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), Status::SWITCHING_PROTOCOLS);
    let stream = response.upgrade().await.unwrap();
    let mut ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
        stream,
        tokio_tungstenite::tungstenite::protocol::Role::Client,
        None,
    )
    .await;
    ws.send(WsMessage::Ping(bytes::Bytes::from_static(b"voice"))).await.unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.unwrap().unwrap().unwrap();
    server.abort();
    assert_eq!(reply, WsMessage::Pong(bytes::Bytes::from_static(b"voice")));
}

fn audit_prefs_gemini_transcript_ids(events: impl IntoIterator<Item = Value>) -> Vec<String> {
    use super::{
        config::{VoiceConversationProvider, VoiceConversationProviderSettings},
        live::{
            contract::{LiveVoiceClientMessage, read_client_message},
            protocol::{ProtocolAction, VoiceProviderProtocol},
        },
    };

    let LiveVoiceClientMessage::Start { scope, .. } = read_client_message(sample_start().as_object().unwrap()).unwrap()
    else {
        unreachable!()
    };
    let settings = VoiceConversationProviderSettings {
        provider: VoiceConversationProvider::GeminiLive,
        api_key: "fixture-key".into(),
        model: "fixture-model".into(),
        voice: None,
    };
    let mut protocol = VoiceProviderProtocol::new(&settings, &scope);
    let mut actions = Vec::new();
    protocol.opened(&mut actions);
    protocol.receive(json!({"setupComplete": {}}).as_object().unwrap(), &mut actions);
    for event in events {
        protocol.receive(event.as_object().unwrap(), &mut actions);
    }
    actions
        .iter()
        .filter_map(|action| match action {
            ProtocolAction::EmitClient(msg) if msg["type"] == "transcript" => msg["itemId"].as_str(),
            _ => None,
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn audit_prefs_gemini_distinguishes_turns_without_activity_markers() {
    let ids = audit_prefs_gemini_transcript_ids(["first", "second"].into_iter().flat_map(|text| {
        [
            json!({"serverContent": {"inputTranscription": {"text": text, "finished": true}}}),
            json!({"serverContent": {"turnComplete": true}}),
        ]
    }));
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1], "the second question must not append to the first");
}

#[test]
fn audit_prefs_gemini_unmarked_turns_after_timed_activity_keep_late_fragments_on_their_turn() {
    let input = |part: Value| json!({"serverContent": {"inputTranscription": part}});
    let ids = audit_prefs_gemini_transcript_ids([
        json!({"voiceActivity": {"type": "ACTIVITY_START", "audioOffset": "1s"}}),
        input(json!({"text": "first", "startOffset": "1.1s", "finished": true})),
        json!({"serverContent": {"turnComplete": true}}),
        input(json!({"text": "second"})),
        input(json!({"text": " late", "startOffset": "1.2s", "finished": true})),
        input(json!({"text": " question", "finished": true})),
        json!({"serverContent": {"turnComplete": true}}),
        input(json!({"text": "third", "finished": true})),
    ]);
    assert_eq!(ids.len(), 5);
    assert_eq!(ids[0], ids[2], "late timestamped fragment belongs to the first turn");
    assert_eq!(ids[1], ids[3], "late fragment must not split the second turn");
    assert_ne!(ids[1], ids[4], "successive unmarked turns must be distinct");
    assert_ne!(ids[0], ids[1]);
    assert_ne!(ids[0], ids[4]);
}

#[tokio::test]
async fn a_direct_call_runs_its_tools_on_the_server() {
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move {
        let (stream, _) = upstream_listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let setup: Value = next_json(&mut ws).await;
        let tools = setup["setup"]["tools"][0]["functionDeclarations"].as_array().unwrap();
        let names: Vec<_> = tools.iter().map(|tool| tool["name"].as_str().unwrap().to_owned()).collect();
        assert_eq!(names, ["list_direct_threads", "read_direct_thread", "reply_direct_thread", "answer_question_form"]);
        ws.send(WsMessage::Text(json!({ "setupComplete": {} }).to_string().into())).await.unwrap();
        let call =
            json!({ "toolCall": { "functionCalls": [{ "id": "c1", "name": "list_direct_threads", "args": {} }] } });
        ws.send(WsMessage::Text(call.to_string().into())).await.unwrap();
        let response: Value = next_json(&mut ws).await;
        // A session tool is not offered here: the provider broke the contract and the call ends.
        let call = json!({ "toolCall": { "functionCalls": [{ "id": "c2", "name": "get_last_reply", "args": {} }] } });
        ws.send(WsMessage::Text(call.to_string().into())).await.unwrap();
        response
    });
    let h = LiveHarness::new(
        "live-direct",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: fixture-model\n",
    );
    h.app.live_voice.set_test_overrides(TestOverrides {
        upstream_url: Some(format!("ws://{upstream_addr}")),
        establish_ms: None,
        idle_ms: None,
        work_idle_ms: None,
    });
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let url = format!("ws://{addr}/api/speech/conversation/live?engine=gemini-live");
    let (mut client, _) = connect_async(ws_request(&url, Some(&format!("http://{addr}")))).await.unwrap();
    client.send(WsMessage::Text(json!({ "type": "start", "scope": "direct" }).to_string().into())).await.unwrap();
    assert_eq!(next_json(&mut client).await["type"], "ready");
    // The client never sees the tool call.
    let end = tokio::time::timeout(Duration::from_secs(5), client.next()).await.unwrap().unwrap().unwrap();
    assert!(matches!(end, WsMessage::Close(Some(frame)) if frame.reason == "provider-error"));
    let response = upstream.await.unwrap();
    let answer = &response["toolResponse"]["functionResponses"][0];
    assert_eq!(answer["id"], "c1");
    assert_eq!(
        serde_json::from_str::<Value>(answer["response"]["output"].as_str().unwrap()).unwrap(),
        json!({ "threads": [], "total": 0 })
    );
    server.abort();
}

#[test]
fn screen_context_never_makes_the_model_speak_nor_cuts_gemini_off() {
    use super::{
        config::{VoiceConversationProvider, VoiceConversationProviderSettings},
        live::{
            contract::{LiveVoiceClientMessage, LiveVoiceScope},
            protocol::{ProtocolAction, VoiceProviderProtocol},
        },
    };

    let ready = |provider, events: &[Value]| {
        let settings = VoiceConversationProviderSettings {
            provider,
            api_key: "fixture-key".into(),
            model: "fixture-model".into(),
            voice: None,
        };
        let mut protocol = VoiceProviderProtocol::new(&settings, &LiveVoiceScope::Direct(Some(None)));
        let mut actions = Vec::new();
        protocol.opened(&mut actions);
        for event in events {
            protocol.receive(event.as_object().unwrap(), &mut actions);
        }
        protocol
    };
    let sent = |actions: &mut Vec<ProtocolAction>| -> Vec<Value> {
        let upstream = |action: ProtocolAction| match action {
            ProtocolAction::SendUpstream(value) => Some(value),
            _ => None,
        };
        actions.drain(..).filter_map(upstream).collect()
    };
    let mut actions = Vec::new();

    let mut gemini = ready(VoiceConversationProvider::GeminiLive, &[json!({ "setupComplete": {} })]);
    let appended = |text: &str| json!({ "clientContent": { "turns": [{ "role": "user", "parts": [{ "text": text }] }], "turnComplete": false } });
    gemini.context("one".into(), &mut actions);
    assert!(sent(&mut actions).is_empty(), "before the first audio");
    gemini.client(LiveVoiceClientMessage::Audio { pcm: "AAA=".into() }, &mut actions);
    assert_eq!(sent(&mut actions)[1..], [appended("one")]);
    let speaking = json!({ "voiceActivity": { "type": "ACTIVITY_START" } });
    gemini.receive(speaking.as_object().unwrap(), &mut actions);
    gemini.context("two".into(), &mut actions);
    assert!(sent(&mut actions).is_empty(), "during a turn");
    let quiet = json!({ "voiceActivity": { "type": "ACTIVITY_END" } });
    gemini.receive(quiet.as_object().unwrap(), &mut actions);
    assert!(sent(&mut actions).is_empty(), "before the answer");
    let done = json!({ "serverContent": { "turnComplete": true } });
    gemini.receive(done.as_object().unwrap(), &mut actions);
    assert_eq!(sent(&mut actions), [appended("two")]);
    gemini.context("two".into(), &mut actions);
    assert!(sent(&mut actions).is_empty(), "already told");

    let events =
        [json!({ "type": "session.created", "session": {} }), json!({ "type": "session.updated", "session": {} })];
    let mut openai = ready(VoiceConversationProvider::OpenAiRealtime, &events);
    openai.context("one".into(), &mut actions);
    let told = sent(&mut actions);
    assert_eq!(told.len(), 1, "no response is asked for");
    assert_eq!(told[0]["type"], "conversation.item.create");
    assert_eq!(told[0]["item"]["role"], "system");
}

#[tokio::test]
async fn a_direct_call_tells_the_model_what_is_on_screen() {
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let h = LiveHarness::new(
        "live-direct-screen",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: fixture-model\n",
    );
    h.app.live_voice.set_test_overrides(TestOverrides {
        upstream_url: Some(format!("ws://{upstream_addr}")),
        establish_ms: None,
        idle_ms: None,
        work_idle_ms: None,
    });
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let url = format!("ws://{addr}/api/speech/conversation/live?engine=gemini-live");
    let (mut client, _) = connect_async(ws_request(&url, Some(&format!("http://{addr}")))).await.unwrap();
    let say = |event: Value| WsMessage::Text(event.to_string().into());
    client.send(say(json!({ "type": "start", "scope": "direct", "conversation": null }))).await.unwrap();
    let (stream, _) = upstream_listener.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    next_json(&mut ws).await;
    ws.send(say(json!({ "setupComplete": {} }))).await.unwrap();
    assert_eq!(next_json(&mut client).await["type"], "ready");
    client.send(say(json!({ "type": "audio", "pcm": "AAA=" }))).await.unwrap();
    next_json(&mut ws).await;
    let told = next_json(&mut ws).await;
    let text = told["clientContent"]["turns"][0]["parts"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("[CodeNomad] No conversation is open"), "{text}");
    server.abort();
}

/// Publishes an agent message as the automation bridge does.
fn agent_says(app: &App, session: &str, text: &str) -> String {
    let input = crate::direct::store::PublishInput {
        thread_id: None,
        target: crate::direct::model::ThreadTarget {
            session_id: session.into(),
            directory: "/repo".into(),
            mission_id: None,
        },
        title: None,
        label: Some(session.into()),
        kind: crate::direct::model::MessageKind::Info,
        text: text.into(),
        choices: Vec::new(),
        source_ref: None,
        client_message_id: None,
        form: None,
    };
    let thread = app.direct.publish_agent_message(input, 1).unwrap().thread.id;
    app.direct.arrived(&thread);
    thread
}

#[tokio::test]
async fn a_direct_call_announces_agent_messages_only_in_a_silence() {
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let h = LiveHarness::new(
        "live-direct-news",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: fixture-model\n",
    );
    h.app.live_voice.set_test_overrides(TestOverrides {
        upstream_url: Some(format!("ws://{upstream_addr}")),
        establish_ms: None,
        idle_ms: None,
        work_idle_ms: None,
    });
    let before = agent_says(&h.app, "orion", "Waiting before the call");
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let url = format!("ws://{addr}/api/speech/conversation/live?engine=gemini-live");
    let (mut client, _) = connect_async(ws_request(&url, Some(&format!("http://{addr}")))).await.unwrap();
    client.send(WsMessage::Text(json!({ "type": "start", "scope": "direct" }).to_string().into())).await.unwrap();
    let (stream, _) = upstream_listener.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    next_json(&mut ws).await;
    let say = |event: Value| WsMessage::Text(event.to_string().into());
    ws.send(say(json!({ "setupComplete": {} }))).await.unwrap();

    // The call opens with what was already waiting.
    let text = next_json(&mut ws).await["realtimeInput"]["text"].as_str().unwrap().to_owned();
    assert!(text.starts_with("[CodeNomad]") && text.contains(&before) && !text.contains("before the call"));
    ws.send(say(json!({ "serverContent": { "turnComplete": true } }))).await.unwrap();

    // Nothing is announced while the user speaks, nor what they read in the meantime.
    ws.send(say(json!({ "voiceActivity": { "type": "ACTIVITY_START" } }))).await.unwrap();
    while next_json(&mut client).await["type"] != "speech-start" {}
    let read = agent_says(&h.app, "guy", "Already read");
    let new = agent_says(&h.app, "michel", "Still new");
    assert!(tokio::time::timeout(Duration::from_millis(900), ws.next()).await.is_err());
    for thread in [&before, &read] {
        let last = h.app.direct.get_thread(thread).unwrap().messages.last().unwrap().id.clone();
        h.app.direct.mark_read(thread, Some(&last)).unwrap();
    }
    ws.send(say(json!({ "voiceActivity": { "type": "ACTIVITY_END" } }))).await.unwrap();
    ws.send(say(json!({ "serverContent": { "turnComplete": true } }))).await.unwrap();
    let text = next_json(&mut ws).await["realtimeInput"]["text"].as_str().unwrap().to_owned();
    assert!(text.contains(&new) && !text.contains(&read));
    assert!(tokio::time::timeout(Duration::from_millis(900), ws.next()).await.is_err());
    server.abort();
}

#[tokio::test]
async fn a_direct_call_never_repeats_the_news_it_just_gave() {
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let h = LiveHarness::new(
        "live-direct-told",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: fixture-model\n",
    );
    h.app.live_voice.set_test_overrides(TestOverrides {
        upstream_url: Some(format!("ws://{upstream_addr}")),
        establish_ms: None,
        idle_ms: None,
        work_idle_ms: None,
    });
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let url = format!("ws://{addr}/api/speech/conversation/live?engine=gemini-live");
    let (mut client, _) = connect_async(ws_request(&url, Some(&format!("http://{addr}")))).await.unwrap();
    client.send(WsMessage::Text(json!({ "type": "start", "scope": "direct" }).to_string().into())).await.unwrap();
    let (stream, _) = upstream_listener.accept().await.unwrap();
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    next_json(&mut ws).await;

    // A message arrives while the user asks what waits, and the assistant looks it up.
    for event in [json!({ "setupComplete": {} }), json!({ "voiceActivity": { "type": "ACTIVITY_START" } })] {
        ws.send(WsMessage::Text(event.to_string().into())).await.unwrap();
    }
    while next_json(&mut client).await["type"] != "activity" {}
    let told = agent_says(&h.app, "orion", "Waiting");
    for event in [
        json!({ "voiceActivity": { "type": "ACTIVITY_END" } }),
        json!({ "toolCall": { "functionCalls": [{ "id": "call-1", "name": "list_direct_threads", "args": {} }] } }),
    ] {
        ws.send(WsMessage::Text(event.to_string().into())).await.unwrap();
    }
    assert!(next_json(&mut ws).await["toolResponse"].to_string().contains(&told));
    ws.send(WsMessage::Text(json!({ "serverContent": { "turnComplete": true } }).to_string().into())).await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(900), ws.next()).await.is_err());

    // A later message is still announced, alone.
    let new = agent_says(&h.app, "guy", "Arrived since");
    let text = next_json(&mut ws).await["realtimeInput"]["text"].as_str().unwrap().to_owned();
    assert!(text.contains(&new) && !text.contains(&told));
    server.abort();
}

#[tokio::test]
async fn live_voice_gemini_handshake_turn_tool_and_secret_redaction() {
    let secret = "gemini-secret-sentinel-key-xyz";
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let seen_key = Arc::new(Mutex::new(None::<String>));
    let seen_key_task = seen_key.clone();
    let upstream_task = tokio::spawn(async move {
        let (stream, _) = upstream_listener.accept().await.unwrap();
        let mut ws = accept_hdr_async(stream, move |req: &ServerRequest, resp: ServerResponse| {
            *seen_key_task.lock().unwrap() =
                req.headers().get("x-goog-api-key").and_then(|v| v.to_str().ok()).map(str::to_owned);
            Ok(resp)
        })
        .await
        .unwrap();

        let setup: Value = next_json(&mut ws).await;
        assert_eq!(setup["setup"]["model"], "models/gemini-live-2.5");
        assert_eq!(
            setup["setup"]["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"],
            "Kore"
        );
        ws.send(WsMessage::Text(json!({ "setupComplete": {} }).to_string().into())).await.unwrap();

        let audio_msg: Value = next_json(&mut ws).await;
        assert_eq!(audio_msg["realtimeInput"]["audio"]["mimeType"], "audio/pcm;rate=16000");
        assert_eq!(audio_msg["realtimeInput"]["audio"]["data"], "AAA=");

        // Emit speech start + tool call + audio + transcript + turnComplete.
        ws.send(WsMessage::Text(
            json!({ "voiceActivity": { "type": "ACTIVITY_START", "audioOffset": "0.5s" } }).to_string().into(),
        ))
        .await
        .unwrap();
        ws.send(WsMessage::Text(
            json!({
                "toolCall": {
                    "functionCalls": [{ "id": "call_1", "name": "send_to_agent", "args": { "text": "Run tests" } }]
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let tool_resp: Value = next_json(&mut ws).await;
        assert_eq!(tool_resp["toolResponse"]["functionResponses"][0]["id"], "call_1");
        assert_eq!(tool_resp["toolResponse"]["functionResponses"][0]["response"]["output"], "Queued");

        ws.send(WsMessage::Text(
            json!({
                "serverContent": {
                    "modelTurn": {
                        "parts": [{ "inlineData": { "mimeType": "audio/pcm; rate=24000", "data": "AQIDBA==" } }]
                    },
                    "outputTranscription": { "text": "Done", "finished": true },
                    "turnComplete": true
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

        // Attempt to echo the secret back to the client: gateway must terminate with provider-error.
        ws.send(WsMessage::Text(
            json!({
                "serverContent": {
                    "outputTranscription": { "text": format!("leaked {secret}"), "finished": true }
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    });

    let h = LiveHarness::new(
        "live-gemini",
        &format!(
            "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: {secret}\n      model: gemini-live-2.5\n      voice: Kore\n"
        ),
    );
    h.app.live_voice.set_test_overrides(TestOverrides {
        upstream_url: Some(format!("ws://{upstream_addr}")),
        establish_ms: Some(4000),
        idle_ms: Some(4000),
        work_idle_ms: None,
    });
    let cancel = CancellationToken::new();
    let (addr, server) = h.serve(cancel).await;
    let url = format!("ws://{addr}/api/speech/conversation/live?engine=gemini-live");
    let (mut client, _) = connect_async(ws_request(&url, Some(&format!("http://{addr}")))).await.unwrap();

    client.send(WsMessage::Text(sample_start().to_string().into())).await.unwrap();
    let ready = next_json(&mut client).await;
    assert_eq!(ready, json!({ "type": "ready", "inputRate": 16000, "outputRate": 24000 }));
    assert_eq!(seen_key.lock().unwrap().as_deref(), Some(secret));

    client.send(WsMessage::Text(json!({ "type": "audio", "pcm": "AAA=" }).to_string().into())).await.unwrap();
    assert_eq!(next_json(&mut client).await, json!({ "type": "activity" }));
    assert_eq!(next_json(&mut client).await, json!({ "type": "speech-start" }));
    let tool_call = next_json(&mut client).await;
    assert_eq!(
        tool_call,
        json!({ "type": "tool-call", "id": "call_1", "name": "send_to_agent", "arguments": { "text": "Run tests" } })
    );
    client
        .send(WsMessage::Text(json!({ "type": "tool-result", "id": "call_1", "output": "Queued" }).to_string().into()))
        .await
        .unwrap();
    assert_eq!(next_json(&mut client).await, json!({ "type": "audio", "pcm": "AQIDBA==" }));
    assert_eq!(
        next_json(&mut client).await,
        json!({ "type": "transcript", "role": "assistant", "text": "Done", "final": true })
    );
    assert_eq!(next_json(&mut client).await, json!({ "type": "turn-complete" }));

    let (code, reason) = next_close(&mut client).await;
    assert_eq!((code, reason.as_str()), (4000, "provider-error"));

    upstream_task.await.unwrap();
    server.abort();
}

#[tokio::test]
async fn live_voice_openai_handshake_tool_truncate_and_cancel_race() {
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let (tool_seen_tx, tool_seen_rx) = tokio::sync::oneshot::channel::<()>();
    let upstream_task = tokio::spawn(async move {
        let (stream, _) = upstream_listener.accept().await.unwrap();
        let mut ws = accept_hdr_async(stream, |req: &ServerRequest, resp: ServerResponse| {
            assert_eq!(req.headers().get("authorization").and_then(|v| v.to_str().ok()), Some("Bearer sk-openai-live"));
            Ok(resp)
        })
        .await
        .unwrap();

        ws.send(WsMessage::Text(json!({ "type": "session.created", "session": {} }).to_string().into())).await.unwrap();
        let update = next_json(&mut ws).await;
        assert_eq!(update["type"], "session.update");
        assert_eq!(update["session"]["audio"]["input"]["transcription"]["model"], "gpt-transcribe");
        assert_eq!(update["session"]["audio"]["output"]["voice"], "marin");
        ws.send(WsMessage::Text(json!({ "type": "session.updated", "session": {} }).to_string().into())).await.unwrap();

        // Stream response created + 960 bytes of 24kHz PCM (20ms) + client interrupt + correlated cancel error.
        ws.send(WsMessage::Text(
            json!({ "type": "response.created", "response": { "id": "resp_1" } }).to_string().into(),
        ))
        .await
        .unwrap();
        let pcm_20ms = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, vec![0u8; 960]);
        ws.send(WsMessage::Text(
            json!({
                "type": "response.output_audio.delta",
                "item_id": "item_1",
                "response_id": "resp_1",
                "content_index": 0,
                "delta": pcm_20ms,
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

        let cancel_msg = next_json(&mut ws).await;
        assert_eq!(cancel_msg["type"], "response.cancel");
        let cancel_event_id = cancel_msg["event_id"].as_str().unwrap().to_owned();
        // Correlated cancel error must NOT kill the session.
        ws.send(WsMessage::Text(
            json!({ "type": "error", "error": { "event_id": cancel_event_id, "message": "already done" } })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();

        let truncate_msg = next_json(&mut ws).await;
        assert_eq!(
            truncate_msg,
            json!({ "type": "conversation.item.truncate", "item_id": "item_1", "content_index": 0, "audio_end_ms": 10 })
        );

        ws.send(WsMessage::Text(
            json!({
                "type": "response.done",
                "response": {
                    "id": "resp_2",
                    "status": "completed",
                    "output": [{
                        "type": "function_call",
                        "status": "completed",
                        "call_id": "fc_1",
                        "name": "get_session_status",
                        "arguments": "{}"
                    }]
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let tool_out = next_json(&mut ws).await;
        assert_eq!(tool_out["type"], "conversation.item.create");
        assert_eq!(tool_out["item"]["call_id"], "fc_1");
        let resp_create = next_json(&mut ws).await;
        assert_eq!(resp_create["type"], "response.create");
        let _ = tool_seen_tx.send(());
        let _ = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
    });

    let h = LiveHarness::new(
        "live-openai",
        "server:\n  voiceConversation:\n    openaiRealtime:\n      apiKey: sk-openai-live\n      model: gpt-realtime\n",
    );
    h.app.live_voice.set_test_overrides(TestOverrides {
        upstream_url: Some(format!("ws://{upstream_addr}")),
        establish_ms: Some(4000),
        idle_ms: Some(4000),
        work_idle_ms: None,
    });
    let cancel = CancellationToken::new();
    let (addr, server) = h.serve(cancel).await;
    let url = format!("ws://{addr}/api/speech/conversation/live?engine=openai-realtime");
    let (mut client, _) = connect_async(ws_request(&url, Some(&format!("http://{addr}")))).await.unwrap();

    client.send(WsMessage::Text(sample_start().to_string().into())).await.unwrap();
    assert_eq!(next_json(&mut client).await, json!({ "type": "ready", "inputRate": 24000, "outputRate": 24000 }));
    assert_eq!(next_json(&mut client).await, json!({ "type": "thinking", "responseId": "resp_1" }));
    let audio = next_json(&mut client).await;
    assert_eq!(audio["type"], "audio");
    assert_eq!(audio["itemId"], "item_1");

    client
        .send(WsMessage::Text(json!({ "type": "interrupt", "responseId": "resp_1" }).to_string().into()))
        .await
        .unwrap();
    client
        .send(WsMessage::Text(
            json!({ "type": "truncate", "itemId": "item_1", "contentIndex": 0, "audioEndMs": 10 }).to_string().into(),
        ))
        .await
        .unwrap();

    assert_eq!(
        next_json(&mut client).await,
        json!({ "type": "tool-call", "id": "fc_1", "name": "get_session_status", "arguments": {}, "responseId": "resp_2" })
    );
    assert_eq!(next_json(&mut client).await, json!({ "type": "turn-complete" }));
    client
        .send(WsMessage::Text(json!({ "type": "tool-result", "id": "fc_1", "output": "idle" }).to_string().into()))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), tool_seen_rx).await.unwrap().unwrap();

    client.send(WsMessage::Text(json!({ "type": "stop" }).to_string().into())).await.unwrap();
    let (code, reason) = next_close(&mut client).await;
    assert_eq!((code, reason.as_str()), (1000, "stopped"));

    upstream_task.await.unwrap();
    server.abort();
}

#[tokio::test]
async fn live_voice_guards_busy_unconfigured_revoked_and_remote_admission() {
    let h = LiveHarness::new(
        "live-guards",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: sk-gem\n      model: gemini-live\n",
    );
    h.app.live_voice.set_test_overrides(TestOverrides {
        upstream_url: None,
        establish_ms: Some(500),
        idle_ms: Some(500),
        work_idle_ms: None,
    });
    let cancel = CancellationToken::new();
    let (addr, server) = h.serve(cancel.clone()).await;
    let client_http = reqwest::Client::builder().no_proxy().build().unwrap();

    // Missing origin -> 403; wrong query -> 404; subprotocol -> 404.
    assert_eq!(
        client_http
            .get(format!("http://{addr}/api/speech/conversation/live?engine=gemini-live"))
            .send()
            .await
            .unwrap()
            .status(),
        Status::FORBIDDEN
    );
    assert_eq!(
        client_http
            .get(format!("http://{addr}/api/speech/conversation/live?engine=classic"))
            .header(header::ORIGIN, format!("http://{addr}"))
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );
    assert_eq!(
        client_http
            .get(format!("http://{addr}/api/speech/conversation/live?engine=gemini-live"))
            .header(header::ORIGIN, format!("http://{addr}"))
            .header(header::SEC_WEBSOCKET_PROTOCOL, "evil")
            .send()
            .await
            .unwrap()
            .status(),
        Status::NOT_FOUND
    );

    // Unconfigured provider closes with (4000, "unconfigured").
    let (mut unconf, _) = connect_async(ws_request(
        &format!("ws://{addr}/api/speech/conversation/live?engine=openai-realtime"),
        Some(&format!("http://{addr}")),
    ))
    .await
    .unwrap();
    assert_eq!(next_close(&mut unconf).await, (4000, "unconfigured".into()));

    // The same user's next call ends the first with (4000, "busy").
    let (mut first, _) = connect_async(ws_request(
        &format!("ws://{addr}/api/speech/conversation/live?engine=gemini-live"),
        Some(&format!("http://{addr}")),
    ))
    .await
    .unwrap();
    // Yield briefly so server registers identity.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let (mut second, _) = connect_async(ws_request(
        &format!("ws://{addr}/api/speech/conversation/live?engine=gemini-live"),
        Some(&format!("http://{addr}")),
    ))
    .await
    .unwrap();
    assert_eq!(next_close(&mut first).await, (4000, "busy".into()));

    // Revoking principal closes active session with (4000, "revoked").
    cancel.cancel();
    assert_eq!(next_close(&mut second).await, (4000, "revoked".into()));
    server.abort();

    // Remote Control HTTPS admission accepts paired browser device upgrade on `/api/speech/conversation/live`.
    let remote_h = LiveHarness::new("live-remote", "server:\n  speech: {}\n");
    let origin = "https://10.0.0.5:9898";
    let issued =
        devices::issue(State(remote_h.app.clone()), axum::body::Bytes::from(format!(r#"{{"origin":"{origin}"}}"#)))
            .await;
    assert_eq!(issued.status(), Status::OK);
    let link: Value = serde_json::from_slice(&axum::body::to_bytes(issued.into_body(), 4096).await.unwrap()).unwrap();
    let code = link["url"].as_str().unwrap().strip_prefix(&format!("{origin}/remote-pair#")).unwrap().to_owned();
    let channel = tls::Channel {
        origin: origin.into(),
        origins: Arc::from([origin.to_owned()]),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(Mutex::new(None)),
    };
    let remote_router = crate::auth::remote_routes()
        .merge(speech::routes())
        .layer(from_fn_with_state((remote_h.app.clone(), None), remote::admit))
        .layer(Extension(channel))
        .with_state(remote_h.app.clone());
    let r_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let r_addr = r_listener.local_addr().unwrap();
    let r_server = tokio::spawn(async move { axum::serve(r_listener, remote_router).await.unwrap() });

    let paired = client_http
        .post(format!("http://{r_addr}/api/remote-control/pair"))
        .header(header::HOST, "10.0.0.5:9898")
        .header(header::ORIGIN, origin)
        .json(&json!({ "code": code }))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), Status::OK);
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();

    let mut req =
        format!("ws://{r_addr}/api/speech/conversation/live?engine=gemini-live").into_client_request().unwrap();
    req.headers_mut().insert(header::HOST, "10.0.0.5:9898".parse().unwrap());
    req.headers_mut().insert(header::ORIGIN, origin.parse().unwrap());
    req.headers_mut().insert(header::COOKIE, cookie.parse().unwrap());
    let (mut remote_ws, _) = connect_async(req).await.unwrap();
    // Reaches gateway through remote admission and returns unconfigured close frame!
    assert_eq!(next_close(&mut remote_ws).await, (4000, "unconfigured".into()));
    r_server.abort();
}
