use super::*;
use crate::http::Http;
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn audit_prefs_live_start_clips_title_to_gateway_utf16_budget() {
    let context = LiveVoiceContext {
        project: "demo".into(),
        branch: format!("{}🚀!", "b".repeat(255)),
        worktree: String::new(),
        title: format!("{}🚀!", "a".repeat(254)),
        status: "idle",
        session_id: None,
    };
    let wire = LiveVoiceClientMessage::Start {
        context,
        memory: None,
    }
    .to_json_string();
    let start: Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(start["context"]["title"], format!("{}🚀", "a".repeat(254)));
    assert_eq!(start["context"]["branch"], "b".repeat(255));
    assert!(start["context"].get("sessionId").is_none());
    assert!(start.get("memory").is_none());

    let with_updates = LiveVoiceClientMessage::Start {
        context: LiveVoiceContext {
            project: "demo".into(),
            branch: "main".into(),
            worktree: String::new(),
            title: "Chat".into(),
            status: "running",
            session_id: Some("ses_123".into()),
        },
        memory: Some("User: Hi".into()),
    }
    .to_json_string();
    let parsed: Value = serde_json::from_str(&with_updates).unwrap();
    assert_eq!(parsed["context"]["sessionId"], "ses_123");
    assert_eq!(parsed["memory"], "User: Hi");

    let direct_wire = LiveVoiceClientMessage::StartDirect {
        conversation: Some(Some("ses_9".into())),
        memory: Some("Assistant: Ready".into()),
    }
    .to_json_string();
    let direct: Value = serde_json::from_str(&direct_wire).unwrap();
    assert_eq!(direct["conversation"], "ses_9");
    assert_eq!(direct["memory"], "Assistant: Ready");
}

#[test]
fn rfc6455_accept_key_matches_spec_vector() {
    assert_eq!(
        native::accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
}

#[test]
fn parse_server_messages_validates_protocol() {
    assert_eq!(
        parse_server_message(
            LiveVoiceEngine::GeminiLive,
            r#"{"type":"ready","inputRate":16000,"outputRate":24000}"#,
        ),
        Some(LiveVoiceServerMessage::Ready {
            input_rate: 16_000,
            output_rate: 24_000,
        })
    );
    assert_eq!(
        parse_server_message(
            LiveVoiceEngine::GeminiLive,
            r#"{"type":"tool-call","id":"call_1","name":"send_to_agent","arguments":{"text":"run tests"}}"#,
        ),
        Some(LiveVoiceServerMessage::ToolCall {
            id: "call_1".into(),
            response_id: None,
            tool: LiveVoiceTool::SendToAgent {
                text: "run tests".into(),
            },
        })
    );
    // OpenAI tool-call requires responseId.
    assert_eq!(
        parse_server_message(
            LiveVoiceEngine::OpenAiRealtime,
            r#"{"type":"tool-call","id":"call_1","name":"get_session_status","arguments":{}}"#,
        ),
        None
    );
    assert_eq!(
        parse_server_message(
            LiveVoiceEngine::GeminiLive,
            r#"{"type":"waiting","active":true}"#,
        ),
        Some(LiveVoiceServerMessage::Waiting { active: true })
    );
    assert_eq!(
        parse_server_message(
            LiveVoiceEngine::OpenAiRealtime,
            r#"{"type":"waiting","active":false}"#,
        ),
        Some(LiveVoiceServerMessage::Waiting { active: false })
    );
    assert_eq!(
        parse_server_message(LiveVoiceEngine::OpenAiRealtime, r#"{"type":"waiting"}"#),
        None
    );
    assert_eq!(
        LiveVoiceCloseReason::from_close_frame(4000, "unconfigured"),
        LiveVoiceCloseReason::Unconfigured
    );
    assert_eq!(
        LiveVoiceCloseReason::from_close_frame(1000, "stopped"),
        LiveVoiceCloseReason::Stopped
    );
}

#[test]
fn native_websocket_client_handshakes_exchanges_json_and_handles_close() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                req.extend_from_slice(&buf[..n]);
                if req.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&req);
            assert!(
                text.starts_with("GET /api/speech/conversation/live?engine=gemini-live HTTP/1.1")
            );
            assert!(
                text.to_ascii_lowercase()
                    .contains("origin: http://127.0.0.1:")
            );
            let key = text
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("sec-websocket-key")
                        .then(|| v.trim().to_owned())
                })
                .unwrap();
            let accept = native::accept_key(&key);
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            stream.write_all(resp.as_bytes()).await.unwrap();

            // Read client masked Start frame.
            let mut head = [0u8; 2];
            stream.read_exact(&mut head).await.unwrap();
            assert_eq!(head[0], 0x81);
            assert_ne!(head[1] & 0x80, 0);
            let len_code = head[1] & 0x7F;
            let len = if len_code < 126 {
                len_code as usize
            } else {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).await.unwrap();
                u16::from_be_bytes(ext) as usize
            };
            let mut mask = [0u8; 4];
            stream.read_exact(&mut mask).await.unwrap();
            let mut body = vec![0u8; len];
            stream.read_exact(&mut body).await.unwrap();
            for (i, b) in body.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
            let client_json: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(client_json["type"], "start");
            assert_eq!(client_json["context"]["project"], "demo");

            // Send unmasked server Ready + Activity frames.
            let ready = br#"{"type":"ready","inputRate":16000,"outputRate":24000}"#;
            stream.write_all(&[0x81, ready.len() as u8]).await.unwrap();
            stream.write_all(ready).await.unwrap();
            let activity = br#"{"type":"activity"}"#;
            stream
                .write_all(&[0x81, activity.len() as u8])
                .await
                .unwrap();
            stream.write_all(activity).await.unwrap();

            // Send server Close(4000, "idle").
            let mut close = Vec::new();
            close.extend_from_slice(&4000u16.to_be_bytes());
            close.extend_from_slice(b"idle");
            stream.write_all(&[0x88, close.len() as u8]).await.unwrap();
            stream.write_all(&close).await.unwrap();
        });

        let backend = Backend {
            client: Http::new().unwrap(),
            base: format!("http://{addr}/"),
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: None,
            client_id: "c_1".into(),
            fresh_mode: false,
        };
        let wake: Wake = std::sync::Arc::new(|| {});
        let mut sock = connect(&backend, LiveVoiceEngine::GeminiLive, wake);

        assert_eq!(sock.events.recv().await.unwrap(), LiveVoiceEvent::Connected);
        assert!(sock.send(&LiveVoiceClientMessage::Start {
            context: LiveVoiceContext {
                project: "demo".into(),
                branch: "main".into(),
                worktree: String::new(),
                title: "Chat".into(),
                status: "idle",
                session_id: None,
            },
            memory: None,
        }));
        assert_eq!(
            sock.events.recv().await.unwrap(),
            LiveVoiceEvent::Message(LiveVoiceServerMessage::Ready {
                input_rate: 16_000,
                output_rate: 24_000,
            })
        );
        assert_eq!(
            sock.events.recv().await.unwrap(),
            LiveVoiceEvent::Message(LiveVoiceServerMessage::Activity)
        );
        assert_eq!(
            sock.events.recv().await.unwrap(),
            LiveVoiceEvent::Closed(LiveVoiceCloseReason::Idle)
        );
        sock.close();
        server.await.unwrap();
    });
}

#[test]
fn audio_queued_when_a_dictation_is_cancelled_never_leaves() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(stream.read_u8().await.unwrap());
            }
            let head = String::from_utf8(head).unwrap();
            let key = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("sec-websocket-key"))
                .map(|(_, key)| native::accept_key(key.trim()))
                .unwrap();
            let reply = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {key}\r\n\r\n"
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
            // The opcodes of every frame until the client leaves.
            let mut opcodes = Vec::new();
            while let Ok(first) = stream.read_u8().await {
                opcodes.push(first & 0x0F);
                let len = match stream.read_u8().await.unwrap() & 0x7F {
                    126 => usize::from(stream.read_u16().await.unwrap()),
                    len => usize::from(len),
                };
                stream.read_exact(&mut vec![0; 4 + len]).await.unwrap();
                if opcodes.len() == 1 {
                    // The start message arrived.
                    stream.write_all(b"\x81\x10{\"type\":\"ready\"}").await.unwrap();
                }
            }
            opcodes
        });
        let backend = Backend {
            client: Http::new().unwrap(),
            base: format!("http://{addr}/"),
            workspace: "ws_1".into(),
            session: "ses_1".into(),
            session_directory: None,
            client_id: "c_1".into(),
            fresh_mode: false,
        };
        let start = dictation::DictationStart {
            sample_rate: 8_000,
            language: None,
            prompt: None,
        };
        let (mut session, socket) =
            dictation::open_native(&backend, &start, std::sync::Arc::new(|| {}));
        tokio::spawn(socket);
        assert_eq!(
            session.events.recv().await.unwrap(),
            dictation::DictationEvent::Ready
        );

        assert!(session.push(&[1; 4_000]) && session.push(&[1; 4_000]));
        session.cancel();

        assert_eq!(server.await.unwrap(), [0x1, 0x8]);
    });
}
