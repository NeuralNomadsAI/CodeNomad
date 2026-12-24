use super::*;
use crate::files::test_http::Http;

#[test]
fn single_part_and_cross_message_group_delete_prune_selected_indexes_and_reject_stale_preview() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.transcript_display.messages.backend = Some(http.backend.clone());
        crate::settings::fixture_transcript(
            &mut s,
            json!({"toolGroupVisibility":"collapsed","showThinkingBlocks":true}),
        );
        s.messages = [
            json!({"id":"m1","type":"assistant","time":{"completed":1},"content":[
                {"type":"text","text":"Intro"},
                {"type":"tool","name":"read","id":"r1","state":{"status":"completed"}},
                {"type":"reasoning","text":"Step one"}
            ]}),
            json!({"id":"m2","type":"assistant","time":{"completed":2},"content":[
                {"type":"tool","name":"read","id":"r2","state":{"status":"completed"}},
                {"type":"tool","name":"grep","id":"g2","state":{"status":"completed"}}
            ]}),
        ]
        .iter()
        .map(|row| crate::history::decode_message(row).unwrap().into())
        .collect();

        let mut rt = runtime(s);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);

        // Copy single reasoning block.
        click(&mut rt, "copy-reasoning-m1:0");
        assert_eq!(clipboard.text().unwrap().as_str(), "Step one");

        // Delete single reasoning block: preview first (CAS revision), then native message read, then prune.
        click(&mut rt, "delete-reasoning-m1:0");
        received(&mut rt, "single part prune dispatch", |s| {
            s.transcript_display.messages.pending()
        })
        .await;
        let preview = http.accept().await;
        assert!(
            preview
                .header
                .starts_with("POST /api/workspaces/owned/session-pruning/preview ")
        );
        assert_eq!(
            preview.body,
            json!({"sessionID":"session","messageID":"m1"})
        );
        preview
            .reply(
                200,
                json!({
                    "status":"preview",
                    "liveMutation":true,
                    "revision":"a".repeat(64),
                    "parts":[
                        {"index":1,"type":"tool","bytes":32},
                        {"index":2,"type":"reasoning","bytes":16}
                    ]
                }),
            )
            .await;
        let msg_read = http.accept().await;
        assert!(
            msg_read
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/message/m1 ")
        );
        msg_read
            .reply(
                200,
                json!({
                    "data": {
                        "id":"m1",
                        "type":"assistant",
                        "time":{"completed":1},
                        "content":[
                            {"type":"text","text":"Intro"},
                            {"type":"tool","name":"read","id":"r1","state":{"status":"completed"}},
                            {"type":"reasoning","text":"Step one"}
                        ]
                    }
                }),
            )
            .await;
        let prune = http.accept().await;
        assert_eq!(
            prune.body,
            json!({
                "sessionID":"session",
                "messageID":"m1",
                "revision":"a".repeat(64),
                "indexes":[2]
            })
        );
        prune
            .reply(
                200,
                json!({"status":"pruned","messageID":"m1","revision":"b".repeat(64),"removedCount":1}),
            )
            .await;
        received(&mut rt, "single part prune settled", |s| {
            !s.transcript_display.messages.pending()
        })
        .await;
        // Drain the post-prune staged_revert boundary refresh GET.
        let revert_read = http.accept().await;
        assert!(
            revert_read
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
        );
        revert_read
            .reply(200, json!({"data":{"id":"session","revert":null}}))
            .await;
        received(&mut rt, "revert read settled", |s| {
            s.transcript_display.messages.read.is_none()
        })
        .await;

        // Group delete resolves shifted server indexes by tool ID ([1, 2] instead of local [0, 1]).
        click(&mut rt, "delete-group-tool-m2:2:r2");
        received(&mut rt, "group prune dispatch", |s| {
            s.transcript_display.messages.pending()
        })
        .await;
        let preview = http.accept().await;
        assert_eq!(
            preview.body,
            json!({"sessionID":"session","messageID":"m2"})
        );
        preview
            .reply(
                200,
                json!({
                    "status":"preview",
                    "liveMutation":true,
                    "revision":"c".repeat(64),
                    "parts":[
                        {"index":1,"type":"tool","bytes":20},
                        {"index":2,"type":"tool","bytes":24}
                    ]
                }),
            )
            .await;
        let msg_read2 = http.accept().await;
        assert!(
            msg_read2
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/message/m2 ")
        );
        msg_read2
            .reply(
                200,
                json!({
                    "data": {
                        "id":"m2",
                        "type":"assistant",
                        "time":{"completed":2},
                        "content":[
                            {"type":"text","text":"Shifted prefix"},
                            {"type":"tool","name":"read","id":"r2","state":{"status":"completed"}},
                            {"type":"tool","name":"grep","id":"g2","state":{"status":"completed"}}
                        ]
                    }
                }),
            )
            .await;
        let prune = http.accept().await;
        assert_eq!(
            prune.body,
            json!({
                "sessionID":"session",
                "messageID":"m2",
                "revision":"c".repeat(64),
                "indexes":[1, 2]
            })
        );
        prune
            .reply(
                200,
                json!({"status":"pruned","messageID":"m2","revision":"d".repeat(64),"removedCount":2}),
            )
            .await;
        received(&mut rt, "group prune settled", |s| {
            !s.transcript_display.messages.pending()
        })
        .await;
        let revert_read2 = http.accept().await;
        assert!(
            revert_read2
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
        );
        revert_read2
            .reply(200, json!({"data":{"id":"session","revert":null}}))
            .await;
        received(&mut rt, "revert read 2 settled", |s| {
            s.transcript_display.messages.read.is_none()
        })
        .await;

        // Mutation between preview and message read must fail closed without issuing prune POST.
        let backend = http.backend.clone();
        let (_cancel_tx, cancel_rx) = bounded(1);
        let attempt = tokio::spawn(async move {
            backend
                .prune_selected_parts(
                    &[PartTarget {
                        message_id: "m1".into(),
                        identity: PartIdentity::Tool { id: "r1".into() },
                    }],
                    &cancel_rx,
                )
                .await
        });
        let stale_preview = http.accept().await;
        assert!(
            stale_preview
                .header
                .starts_with("POST /api/workspaces/owned/session-pruning/preview ")
        );
        stale_preview
            .reply(
                200,
                json!({
                    "status":"preview",
                    "liveMutation":true,
                    "revision":"e".repeat(64),
                    "parts":[
                        {"index":1,"type":"tool","bytes":32},
                        {"index":2,"type":"reasoning","bytes":16}
                    ]
                }),
            )
            .await;
        let shifted_read = http.accept().await;
        assert!(
            shifted_read
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/message/m1 ")
        );
        shifted_read
            .reply(
                200,
                json!({
                    "data": {
                        "id":"m1",
                        "type":"assistant",
                        "time":{"completed":1},
                        "content":[
                            {"type":"text","text":"Intro"},
                            {"type":"tool","name":"read","id":"r1","state":{"status":"completed"}}
                        ]
                    }
                }),
            )
            .await;
        assert_eq!(
            attempt.await.unwrap().unwrap_err().to_string(),
            "pruning selection changed"
        );

        // Even if the part shape matches, another tool occupying the old index fails closed.
        let backend2 = http.backend.clone();
        let (_cancel_tx2, cancel_rx2) = bounded(1);
        let attempt2 = tokio::spawn(async move {
            backend2
                .prune_selected_parts(
                    &[PartTarget {
                        message_id: "m1".into(),
                        identity: PartIdentity::Tool { id: "r1".into() },
                    }],
                    &cancel_rx2,
                )
                .await
        });
        let preview2 = http.accept().await;
        preview2
            .reply(
                200,
                json!({
                    "status":"preview",
                    "liveMutation":true,
                    "revision":"f".repeat(64),
                    "parts":[{"index":1,"type":"tool","bytes":32}]
                }),
            )
            .await;
        let wrong_id_read = http.accept().await;
        wrong_id_read
            .reply(
                200,
                json!({
                    "data": {
                        "id":"m1",
                        "type":"assistant",
                        "time":{"completed":1},
                        "content":[
                            {"type":"text","text":"Intro"},
                            {"type":"tool","name":"read","id":"different_tool","state":{"status":"completed"}}
                        ]
                    }
                }),
            )
            .await;
        assert_eq!(
            attempt2.await.unwrap().unwrap_err().to_string(),
            "pruning selection changed"
        );

        // Duplicate reasoning content in the local snapshot fails closed before any HTTP request.
        rt.state.messages.push(
            crate::history::decode_message(&json!({
                "id":"m3",
                "type":"assistant",
                "time":{"completed":3},
                "content":[
                    {"type":"reasoning","text":"Duplicate thought"},
                    {"type":"reasoning","text":"Duplicate thought"}
                ]
            }))
            .unwrap()
            .into(),
        );
        delete_parts(
            &mut rt.state,
            vec![PartTarget {
                message_id: "m3".into(),
                identity: PartIdentity::Reasoning {
                    text: "Duplicate thought".into(),
                    truncated_units: None,
                    created: None,
                    completed: None,
                },
            }],
        );
        assert!(!rt.state.transcript_display.messages.pending());
        assert!(matches!(
            rt.state
                .transcript_display
                .messages
                .errors
                .front()
                .map(|error| &error.message),
            Some(ErrorMessage::Key("messagePart.actions.deleteFailedMessage"))
        ));
        http.quiet().await;
    });
}

#[test]
fn turn_wide_eraser_covers_preceding_technical_messages_and_tts_respects_playback_support() {
    use codenomad_client::settings::speech::SpeechCapabilities;

    let _playback = crate::platform::speech::playback::mock_playback(true);
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.transcript_display.messages.backend = Some(http.backend.clone());
        // What is stored. `Message content` hides reasoning, so the transcript's window omits it.
        let tool =
            |id: &str| json!({"type":"tool","name":"read","id":id,"state":{"status":"completed"}});
        let thought = json!({"type":"reasoning","text":"Inspecting files"});
        let reply = |id: &str, content: serde_json::Value| json!({"id":id,"type":"assistant","time":{"completed":1},"content":content});
        let text = |text: &str| json!({"type":"text","text":text});
        let user = json!({"id":"u1","type":"user","text":"Check the repo"});
        let a0 = reply("a0", json!([thought, text("Let me look."), tool("call_0")]));
        let a1 = reply("a1", json!([thought, tool("call_1")]));
        let note = json!({"id":"sys","type":"system","text":"Instructions changed"});
        let a2 = reply("a2", json!([thought, text("Everything looks clean.")]));
        s.messages = [
            user.clone(),
            reply("a0", json!([text("Let me look."), tool("call_0")])),
            reply("a1", json!([tool("call_1")])),
            reply("a2", json!([text("Everything looks clean.")])),
        ]
        .iter()
        .map(|row| crate::history::decode_message(row).unwrap().into())
        .collect();
        http.backend.set_window_filter(Some("reasoning=1".into()));

        let speech_caps = |streaming: bool| SpeechCapabilities {
            available: true,
            configured: true,
            provider: "openai".into(),
            supports_stt: true,
            supports_tts: true,
            supports_streaming_tts: streaming,
            stt_model: "whisper-1".into(),
            tts_model: "tts-1".into(),
            tts_voice: "alloy".into(),
            tts_formats: vec!["mp3".into()],
            streaming_tts_formats: if streaming {
                vec!["mp3".into()]
            } else {
                vec![]
            },
            stt_configured: true,
            tts_configured: true,
            sound_providers: Vec::new(),
            stt_provider: None,
            tts_provider: None,
            voice_conversation: None,
            desktop_voice_conversation_engine: false,
            desktop_live_voice_consents: Default::default(),
            direct_call_conversations: false,
        };

        // Streaming playback mode (default) with supports_streaming_tts = false must hide Speak.
        s.composer.voice.fixture_capabilities(speech_caps(false));

        let mut rt = runtime(s);
        assert!(
            rt.find("speak-message-a2").is_none(),
            "Speak must stay hidden when streaming playback mode is unsupported"
        );
        assert!(
            rt.find("prune-message-a2").is_some(),
            "Eraser must appear on a2: replies before it in the response have technical parts"
        );

        // Enabling streaming TTS exposes Speak on a2.
        rt.update(|s, _| {
            s.composer.voice.fixture_capabilities(speech_caps(true));
        });
        settle(&mut rt);
        assert!(
            rt.find("speak-message-a2").is_some(),
            "Speak must appear when speech playback support is available"
        );

        // The confirmation counts what is stored, back to a0's text: its reasoning stays.
        activate_inline(&mut rt, "prune-message-a2");
        let preview = |parts: &[(u64, &str)]| {
            let parts: Vec<_> = parts
                .iter()
                .map(|(index, kind)| json!({"index":index,"type":kind,"bytes":16}))
                .collect();
            json!({"status":"preview","liveMutation":true,"revision":"1".repeat(64),"parts":parts})
        };
        serve_response(
            &http,
            json!([user, a0, a1, note, a2]),
            &[
                (&a2, preview(&[(0, "reasoning")])),
                (&a1, preview(&[(0, "reasoning"), (1, "tool")])),
                (&a0, preview(&[(0, "reasoning"), (2, "tool")])),
            ],
        )
        .await;
        received(&mut rt, "turn-wide confirmation", |s| {
            s.transcript_display
                .messages
                .confirmation_open(&s.input_scope)
        })
        .await;
        settle(&mut rt);
        assert!(
            rt.elements().iter().any(|el| {
                el.text.as_deref().is_some_and(|txt| {
                    txt.contains("Tool outputs: 2") && txt.contains("reasoning blocks: 2")
                })
            }),
            "confirmation dialog must display turn-wide tool/reasoning counts"
        );
        click(&mut rt, "file-decision-confirm");
        for (id, indexes) in [
            ("a0", json!([2])),
            ("a1", json!([0, 1])),
            ("a2", json!([0])),
        ] {
            let prune = http.accept().await;
            let count = indexes.as_array().unwrap().len();
            assert_eq!(
                prune.body,
                json!({"sessionID":"session","messageID":id,"revision":"1".repeat(64),"indexes":indexes})
            );
            prune
                .reply(
                    200,
                    json!({"status":"pruned","messageID":id,"revision":"2".repeat(64),"removedCount":count}),
                )
                .await;
        }
        received(&mut rt, "turn-wide prune settled", |s| {
            !s.transcript_display.messages.pending()
        })
        .await;
        let revert_read = http.accept().await;
        revert_read
            .reply(200, json!({"data":{"id":"session","revert":null}}))
            .await;
        received(&mut rt, "revert read settled", |s| {
            s.transcript_display.messages.read.is_none()
        })
        .await;
        http.quiet().await;
    });
}
