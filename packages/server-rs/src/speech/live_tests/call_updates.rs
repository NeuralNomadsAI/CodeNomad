//! Tests for backlog #28 live voice updates: contract extensions, structured error classification,
//! unified spoken rules, OpenAI VAD padding, proactive announcements, and idle ceilings.
use axum::{Json, Router, extract::Path, routing::get};
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, frame::coding::CloseCode};

use super::*;
use crate::{
    Workspace,
    speech::{
        config::{VoiceConversationProvider, VoiceConversationProviderSettings},
        live::{
            contract::{
                LIVE_VOICE_MEMORY_BYTES, LiveVoiceClientMessage, LiveVoiceContext, LiveVoiceEndReason, LiveVoiceScope,
                read_client_message,
            },
            errors::{ErrorBreaker, ErrorClass, classify_gemini_close, classify_gemini_error, classify_openai_error},
            protocol::{ProtocolAction, VoiceProviderProtocol},
        },
    },
};

fn provider_settings(provider: VoiceConversationProvider) -> VoiceConversationProviderSettings {
    VoiceConversationProviderSettings {
        provider,
        api_key: "fixture-key".into(),
        model: "fixture-model".into(),
        voice: None,
    }
}

fn ready_protocol(provider: VoiceConversationProvider, scope: &LiveVoiceScope) -> VoiceProviderProtocol {
    let mut proto = VoiceProviderProtocol::new(&provider_settings(provider), scope);
    let mut actions = Vec::new();
    match provider {
        VoiceConversationProvider::OpenAiRealtime => {
            proto.receive(json!({ "type": "session.created", "session": {} }).as_object().unwrap(), &mut actions);
            proto.receive(json!({ "type": "session.updated", "session": {} }).as_object().unwrap(), &mut actions);
        }
        VoiceConversationProvider::GeminiLive => {
            proto.opened(&mut actions);
            proto.receive(json!({ "setupComplete": {} }).as_object().unwrap(), &mut actions);
        }
    }
    proto
}

fn stop_reason(actions: &[ProtocolAction]) -> Option<LiveVoiceEndReason> {
    actions.iter().find_map(|action| match action {
        ProtocolAction::Stop(reason) => Some(*reason),
        _ => None,
    })
}

async fn mock_opencode(app: &Shared, dir: &PathBuf) -> tokio::task::JoinHandle<()> {
    let workspace_dir = dir.join("workspace");
    std::fs::create_dir_all(&workspace_dir).unwrap();
    let other_dir = dir.join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    let ws_str = workspace_dir.to_string_lossy().into_owned();
    let other_str = other_dir.to_string_lossy().into_owned();
    let oc = Router::new().route(
        "/api/session/{id}",
        get(move |Path(id): Path<String>| {
            let ws_str = ws_str.clone();
            let other_str = other_str.clone();
            async move {
                match id.as_str() {
                    "ses_a" => (
                        Status::OK,
                        Json(json!({
                            "data": { "id": "ses_a", "title": "Alpha", "location": { "directory": ws_str } }
                        })),
                    ),
                    "ses_sub" => (
                        Status::OK,
                        Json(json!({
                            "data": {
                                "id": "ses_sub",
                                "parentID": "ses_a",
                                "title": "Sub",
                                "location": { "directory": ws_str }
                            }
                        })),
                    ),
                    "ses_foreign" => (
                        Status::OK,
                        Json(json!({
                            "data": { "id": "ses_foreign", "title": "Foreign", "location": { "directory": other_str } }
                        })),
                    ),
                    "ses_cn_schedule_1" => (
                        Status::OK,
                        Json(json!({
                            "data": { "id": "ses_cn_schedule_1", "title": "Carrier", "location": { "directory": ws_str } }
                        })),
                    ),
                    "ses_cyc_a" => (
                        Status::OK,
                        Json(json!({
                            "data": {
                                "id": "ses_cyc_a",
                                "parentID": "ses_cyc_b",
                                "title": "Cycle A",
                                "location": { "directory": ws_str }
                            }
                        })),
                    ),
                    "ses_cyc_b" => (
                        Status::OK,
                        Json(json!({
                            "data": {
                                "id": "ses_cyc_b",
                                "parentID": "ses_cyc_a",
                                "title": "Cycle B",
                                "location": { "directory": ws_str }
                            }
                        })),
                    ),
                    _ => (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": id }))),
                }
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    app.native.replace_test_endpoint(listener.local_addr().unwrap());
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        location: json!({ "directory": workspace_dir }),
        path: workspace_dir,
        name: None,
        status: "running",
        proxy_path: String::new(),
        binary_id: Default::default(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        temporary: None,
    });
    tokio::spawn(async move { axum::serve(listener, oc).await.unwrap() })
}

async fn connect_pair(
    h: &LiveHarness,
    engine: &str,
    start: Value,
) -> (
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    tokio::task::JoinHandle<()>,
) {
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    h.app.live_voice.set_test_overrides(TestOverrides {
        upstream_url: Some(format!("ws://{upstream_addr}")),
        establish_ms: Some(4000),
        idle_ms: Some(4000),
        work_idle_ms: None,
    });
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let url = format!("ws://{addr}/api/speech/conversation/live?engine={engine}");
    let (mut client, _) = connect_async(ws_request(&url, Some(&format!("http://{addr}")))).await.unwrap();
    client.send(WsMessage::Text(start.to_string().into())).await.unwrap();
    let (stream, _) = upstream_listener.accept().await.unwrap();
    let upstream = tokio_tungstenite::accept_async(stream).await.unwrap();
    (client, upstream, server)
}

async fn connect_pair_with_timers(
    h: &LiveHarness,
    engine: &str,
    start: Value,
    idle_ms: u64,
    work_idle_ms: u64,
) -> (
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
    tokio::task::JoinHandle<()>,
) {
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    h.app.live_voice.set_test_overrides(TestOverrides {
        upstream_url: Some(format!("ws://{upstream_addr}")),
        establish_ms: Some(4000),
        idle_ms: Some(idle_ms),
        work_idle_ms: Some(work_idle_ms),
    });
    let (addr, server) = h.serve(CancellationToken::new()).await;
    let url = format!("ws://{addr}/api/speech/conversation/live?engine={engine}");
    let (mut client, _) = connect_async(ws_request(&url, Some(&format!("http://{addr}")))).await.unwrap();
    client.send(WsMessage::Text(start.to_string().into())).await.unwrap();
    let (stream, _) = upstream_listener.accept().await.unwrap();
    let upstream = tokio_tungstenite::accept_async(stream).await.unwrap();
    (client, upstream, server)
}

#[test]
fn contract_accepts_legacy_and_updated_start_messages_and_rejects_bad_fields() {
    let read = |v: Value| read_client_message(v.as_object().unwrap());
    let legacy = read(sample_start());
    assert!(matches!(
        legacy,
        Some(LiveVoiceClientMessage::Start {
            scope: LiveVoiceScope::Session(LiveVoiceContext { session_id: None, .. }),
            history: None,
            memory: None,
        })
    ));

    let mut modern = sample_start();
    modern["context"]["sessionId"] = json!("ses_a");
    modern["memory"] = json!("User: hi");
    assert!(matches!(
        read(modern),
        Some(LiveVoiceClientMessage::Start {
            scope: LiveVoiceScope::Session(LiveVoiceContext { session_id: Some(ref sid), .. }),
            history: None,
            memory: Some(ref mem),
        }) if sid == "ses_a" && mem == "User: hi"
    ));

    let mut bad_id = sample_start();
    bad_id["context"]["sessionId"] = json!("../bad");
    assert!(read(bad_id).is_none());

    let mut oversized = sample_start();
    oversized["memory"] = json!("x".repeat(LIVE_VOICE_MEMORY_BYTES + 1));
    assert!(read(oversized).is_none());

    assert!(matches!(
        read(json!({ "type": "start", "scope": "direct", "conversation": "ses_a", "memory": "   " })),
        Some(LiveVoiceClientMessage::Start {
            scope: LiveVoiceScope::Direct(Some(Some(ref sid))),
            memory: None,
            ..
        }) if sid == "ses_a"
    ));
}

#[test]
fn error_classification_and_anti_loop_breaker() {
    for code in [
        "response_cancel_not_active",
        "conversation_already_has_active_response",
        "input_audio_buffer_commit_empty",
        "item_truncate_invalid_item_id",
    ] {
        assert_eq!(classify_openai_error(json!({ "code": code }).as_object().unwrap()), ErrorClass::BenignRace);
    }
    for code in
        ["session_expired", "server_error", "service_unavailable", "overloaded", "rate_limit_exceeded", "timeout"]
    {
        assert_eq!(classify_openai_error(json!({ "code": code }).as_object().unwrap()), ErrorClass::Reconnectable);
    }
    for code in ["invalid_api_key", "insufficient_quota", "model_not_found"] {
        assert_eq!(classify_openai_error(json!({ "code": code }).as_object().unwrap()), ErrorClass::Fatal);
    }

    assert_eq!(
        classify_gemini_error(json!({ "code": 503, "status": "UNAVAILABLE" }).as_object().unwrap()),
        LiveVoiceEndReason::ProviderDisconnected
    );
    assert_eq!(
        classify_gemini_error(json!({ "code": 400, "status": "INVALID_ARGUMENT" }).as_object().unwrap()),
        LiveVoiceEndReason::ProviderError
    );
    let close_1007 = CloseFrame { code: CloseCode::Invalid, reason: "bad".into() };
    let close_1011 = CloseFrame { code: CloseCode::Error, reason: "transient".into() };
    let close_1008 = CloseFrame { code: CloseCode::Policy, reason: "idle".into() };
    assert_eq!(classify_gemini_close(Some(&close_1007)), LiveVoiceEndReason::ProviderError);
    assert_eq!(classify_gemini_close(Some(&close_1011)), LiveVoiceEndReason::ProviderDisconnected);
    assert_eq!(classify_gemini_close(Some(&close_1008)), LiveVoiceEndReason::ProviderDisconnected);

    let mut breaker = ErrorBreaker::default();
    let t0 = std::time::Instant::now();
    assert!(!breaker.trip(t0));
    assert!(!breaker.trip(t0 + Duration::from_secs(10)));
    assert!(breaker.trip(t0 + Duration::from_secs(20)));
    assert!(!breaker.trip(t0 + Duration::from_secs(60)));

    // Protocol handles two benign races, trips on the third, and maps failed response.done cleanly.
    let scope = LiveVoiceScope::Direct(None);
    let mut proto = ready_protocol(VoiceConversationProvider::OpenAiRealtime, &scope);
    let mut actions = Vec::new();
    for _ in 0..2 {
        actions.clear();
        proto.receive(
            json!({ "type": "error", "error": { "code": "response_cancel_not_active" } }).as_object().unwrap(),
            &mut actions,
        );
        assert_eq!(stop_reason(&actions), None);
    }
    actions.clear();
    proto.receive(
        json!({ "type": "error", "error": { "code": "conversation_already_has_active_response" } })
            .as_object()
            .unwrap(),
        &mut actions,
    );
    assert_eq!(stop_reason(&actions), Some(LiveVoiceEndReason::ProviderError));

    let mut transient = ready_protocol(VoiceConversationProvider::OpenAiRealtime, &scope);
    actions.clear();
    transient.receive(
        json!({
            "type": "response.done",
            "response": { "id": "r1", "status": "failed", "status_details": { "error": { "code": "server_error" } } }
        })
        .as_object()
        .unwrap(),
        &mut actions,
    );
    assert_eq!(stop_reason(&actions), Some(LiveVoiceEndReason::ProviderDisconnected));

    let mut fatal = ready_protocol(VoiceConversationProvider::OpenAiRealtime, &scope);
    actions.clear();
    fatal.receive(
        json!({ "type": "response.done", "response": { "id": "r2", "status": "failed" } }).as_object().unwrap(),
        &mut actions,
    );
    assert_eq!(stop_reason(&actions), Some(LiveVoiceEndReason::ProviderError));
}

#[test]
fn unified_rules_vad_prefix_padding_and_recall_vs_resume() {
    let ctx = LiveVoiceContext {
        project: "demo".into(),
        branch: "main".into(),
        worktree: String::new(),
        title: "Alpha".into(),
        status: "idle",
        session_id: Some("ses_a".into()),
    };
    let mut openai = VoiceProviderProtocol::new(
        &provider_settings(VoiceConversationProvider::OpenAiRealtime),
        &LiveVoiceScope::Session(ctx),
    );
    openai.recall("User: check tests");
    let mut actions = Vec::new();
    openai.receive(json!({ "type": "session.created", "session": {} }).as_object().unwrap(), &mut actions);
    let update = actions
        .iter()
        .find_map(|a| match a {
            ProtocolAction::SendUpstream(v) => Some(v),
            _ => None,
        })
        .unwrap();
    let input = &update["session"]["audio"]["input"];
    assert_eq!(input["turn_detection"]["prefix_padding_ms"], 500);
    assert!(input.get("noise_reduction").is_none());
    let instructions = update["session"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("Never read file paths, URLs, IDs, hashes or code aloud"));
    assert!(instructions.contains("Ask only one question at a time."));
    assert!(instructions.contains("greet normally"));
    assert!(!instructions.contains("do not greet the user again"));

    let mut gemini = VoiceProviderProtocol::new(
        &provider_settings(VoiceConversationProvider::GeminiLive),
        &LiveVoiceScope::Direct(Some(None)),
    );
    gemini.resume("Assistant: earlier");
    actions.clear();
    gemini.opened(&mut actions);
    let setup = actions
        .iter()
        .find_map(|a| match a {
            ProtocolAction::SendUpstream(v) => Some(v),
            _ => None,
        })
        .unwrap();
    assert_eq!(setup["setup"]["realtimeInputConfig"], json!({ "activityHandling": "START_OF_ACTIVITY_INTERRUPTS" }));
    let g_instructions = setup["setup"]["systemInstruction"]["parts"][0]["text"].as_str().unwrap();
    assert!(g_instructions.contains("Never read file paths, URLs, IDs, hashes or code aloud"));
    assert!(g_instructions.contains("do not greet the user again"));
}

#[tokio::test]
async fn session_call_announces_owned_events_dedups_and_cancels_settled_requests() {
    let h = LiveHarness::new(
        "live-session-updates",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: fixture-model\n",
    );
    let oc = mock_opencode(&h.app, &h.dir).await;
    let mut start = sample_start();
    start["context"]["sessionId"] = json!("ses_a");
    let (mut client, mut ws, server) = connect_pair(&h, "gemini-live", start).await;
    let say = |v: Value| WsMessage::Text(v.to_string().into());
    next_json(&mut ws).await;
    ws.send(say(json!({ "setupComplete": {} }))).await.unwrap();
    assert_eq!(next_json(&mut client).await["type"], "ready");

    // Hold announcements during user speech, settle one permission, then announce only live events.
    ws.send(say(json!({ "voiceActivity": { "type": "ACTIVITY_START" } }))).await.unwrap();
    while next_json(&mut client).await["type"] != "speech-start" {}
    h.app.live_voice.observe_event(&json!({
        "type": "permission.asked",
        "data": { "sessionID": "ses_sub", "id": "perm_gone", "permission": "shell" }
    }));
    h.app.live_voice.observe_event(&json!({
        "type": "permission.replied",
        "data": { "requestID": "perm_gone" }
    }));
    h.app.live_voice.observe_event(&json!({
        "type": "permission.asked",
        "data": { "sessionID": "ses_foreign", "id": "perm_foreign", "permission": "shell" }
    }));
    h.app.live_voice.observe_event(&json!({
        "type": "permission.asked",
        "data": { "sessionID": "ses_cn_schedule_1", "id": "perm_carrier", "permission": "shell" }
    }));
    h.app.live_voice.observe_event(&json!({
        "type": "permission.asked",
        "data": { "sessionID": "ses_cyc_a", "id": "perm_cycle", "permission": "shell" }
    }));
    h.app.live_voice.observe_event(&json!({
        "type": "permission.asked",
        "data": { "sessionID": "ses_sub", "id": "perm_live", "permission": "edit" }
    }));
    h.app.live_voice.observe_event(&json!({
        "type": "session.execution.succeeded",
        "data": { "sessionID": "ses_foreign" }
    }));
    h.app.live_voice.observe_event(&json!({
        "type": "session.execution.succeeded",
        "data": { "sessionID": "ses_cn_schedule_1" }
    }));
    assert!(tokio::time::timeout(Duration::from_millis(300), ws.next()).await.is_err());

    ws.send(say(json!({ "voiceActivity": { "type": "ACTIVITY_END" } }))).await.unwrap();
    ws.send(say(json!({ "serverContent": { "turnComplete": true } }))).await.unwrap();
    let text = next_json(&mut ws).await["realtimeInput"]["text"].as_str().unwrap().to_owned();
    assert!(text.contains("Permission requested") && text.contains("Alpha") && text.contains("edit"), "{text}");

    // Identical failure inside 30 s is deduplicated.
    ws.send(say(json!({ "serverContent": { "turnComplete": true } }))).await.unwrap();
    let fail_event = json!({
        "type": "session.execution.failed",
        "data": { "sessionID": "ses_a", "error": { "message": "Boom" } }
    });
    h.app.live_voice.observe_event(&fail_event);
    let fail_text = next_json(&mut ws).await["realtimeInput"]["text"].as_str().unwrap().to_owned();
    assert!(fail_text.contains("Conversation failed") && fail_text.contains("Boom"), "{fail_text}");
    ws.send(say(json!({ "serverContent": { "turnComplete": true } }))).await.unwrap();
    h.app.live_voice.observe_event(&fail_event);
    assert!(tokio::time::timeout(Duration::from_millis(350), ws.next()).await.is_err());

    // Question forms are announced in Session calls, and settled ones are dropped.
    h.app.live_voice.observe_event(&json!({
        "type": "form.created",
        "data": { "form": { "id": "form_gone", "sessionID": "ses_a", "title": "Gone", "metadata": { "kind": "question" } } }
    }));
    h.app.live_voice.observe_event(&json!({
        "type": "form.cancelled",
        "data": { "id": "form_gone" }
    }));
    h.app.live_voice.observe_event(&json!({
        "type": "form.created",
        "data": { "form": { "id": "form_1", "sessionID": "ses_a", "title": "Pick one", "metadata": { "kind": "question" } } }
    }));
    let q_text = next_json(&mut ws).await["realtimeInput"]["text"].as_str().unwrap().to_owned();
    assert!(q_text.contains("Question waiting") && q_text.contains("Pick one"), "{q_text}");

    server.abort();
    oc.abort();
}

#[tokio::test]
async fn direct_call_tracks_conversations_without_duplicating_questions() {
    let h = LiveHarness::new(
        "live-direct-updates",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: fixture-model\n",
    );
    let oc = mock_opencode(&h.app, &h.dir).await;
    let thread = agent_says(&h.app, "orion", "Waiting thread");
    let start = json!({ "type": "start", "scope": "direct", "conversation": "ses_a", "memory": "User: hi" });
    let (mut client, mut ws, server) = connect_pair(&h, "gemini-live", start).await;
    let say = |v: Value| WsMessage::Text(v.to_string().into());
    next_json(&mut ws).await;
    ws.send(say(json!({ "setupComplete": {} }))).await.unwrap();
    assert_eq!(next_json(&mut client).await["type"], "ready");

    // Memory does not suppress the initial waiting Direct thread announcement.
    let first = next_json(&mut ws).await["realtimeInput"]["text"].as_str().unwrap().to_owned();
    assert!(first.contains(&thread), "{first}");
    ws.send(say(json!({ "serverContent": { "turnComplete": true } }))).await.unwrap();

    // Question forms are skipped in Direct calls (Direct receives them as cards).
    h.app.live_voice.observe_event(&json!({
        "type": "form.created",
        "data": { "form": { "id": "form_d", "sessionID": "ses_a", "title": "Skip me", "metadata": { "kind": "question" } } }
    }));
    assert!(tokio::time::timeout(Duration::from_millis(300), ws.next()).await.is_err());

    h.app.live_voice.observe_event(&json!({
        "type": "session.execution.succeeded",
        "data": { "sessionID": "ses_a" }
    }));
    let done = next_json(&mut ws).await["realtimeInput"]["text"].as_str().unwrap().to_owned();
    assert!(done.contains("Conversation finished") && done.contains("Alpha"), "{done}");

    server.abort();
    oc.abort();
}

#[tokio::test]
async fn working_agent_suspends_idle_timeout_until_completion_or_ceiling() {
    let h = LiveHarness::new(
        "live-work-idle",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: fixture-model\n",
    );
    let mut start = sample_start();
    start["context"]["sessionId"] = json!("ses_a");
    start["context"]["status"] = json!("running");
    let (mut client, mut ws, server) = connect_pair_with_timers(&h, "gemini-live", start, 250, 750).await;
    let say = |v: Value| WsMessage::Text(v.to_string().into());
    next_json(&mut ws).await;
    ws.send(say(json!({ "setupComplete": {} }))).await.unwrap();
    assert_eq!(next_json(&mut client).await["type"], "ready");
    assert_eq!(next_json(&mut client).await, json!({ "type": "waiting", "active": true }));

    // Stays open past idle_ms (250 ms), then closes at work_idle_ms (750 ms).
    let early = tokio::time::timeout(Duration::from_millis(400), client.next()).await;
    assert!(early.is_err(), "idle timeout fired while agent was still running");
    assert_eq!(next_close(&mut client).await, (4000, "idle".into()));
    server.abort();

    // Once the agent finishes, waiting flips false and idle_ms closes the call.
    let mut start_done = sample_start();
    start_done["context"]["sessionId"] = json!("ses_a");
    start_done["context"]["status"] = json!("running");
    let (mut client2, mut ws2, server2) = connect_pair_with_timers(&h, "gemini-live", start_done, 200, 3000).await;
    next_json(&mut ws2).await;
    ws2.send(say(json!({ "setupComplete": {} }))).await.unwrap();
    assert_eq!(next_json(&mut client2).await["type"], "ready");
    assert_eq!(next_json(&mut client2).await, json!({ "type": "waiting", "active": true }));
    h.app.live_voice.observe_event(&json!({
        "type": "session.execution.succeeded",
        "data": { "sessionID": "ses_a" }
    }));
    assert_eq!(next_json(&mut client2).await, json!({ "type": "waiting", "active": false }));
    assert_eq!(next_close(&mut client2).await, (4000, "idle".into()));
    server2.abort();
}

#[tokio::test]
async fn start_with_history_and_memory_prefers_resume_instructions() {
    let h = LiveHarness::new(
        "live-resume-vs-memory",
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: fixture-model\n",
    );
    let mut start = sample_start();
    start["history"] = json!("Assistant: in progress");
    start["memory"] = json!("User: older call");
    let (_client, mut ws, server) = connect_pair(&h, "gemini-live", start).await;
    let setup = next_json(&mut ws).await;
    let instructions = setup["setup"]["systemInstruction"]["parts"][0]["text"].as_str().unwrap();
    assert!(instructions.contains("do not greet the user again"), "{instructions}");
    assert!(!instructions.contains("greet normally"), "{instructions}");
    server.abort();
}
