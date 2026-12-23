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
        s.messages = [
            json!({"id":"u1","type":"user","text":"Check the repo"}),
            json!({"id":"a1","type":"assistant","time":{"completed":1},"content":[
                {"type":"reasoning","text":"Inspecting files"},
                {"type":"tool","name":"read","id":"call_1","state":{"status":"completed"}}
            ]}),
            json!({"id":"a2","type":"assistant","time":{"completed":2},"content":[
                {"type":"text","text":"Everything looks clean."}
            ]}),
        ]
        .iter()
        .map(|row| crate::history::decode_message(row).unwrap().into())
        .collect();

        let speech_caps = |streaming: bool| SpeechCapabilities {
            available: true,
            configured: true,
            provider: "openai".into(),
            supports_stt: true,
            supports_live_stt: false,
            supports_tts: true,
            supports_streaming_tts: streaming,
            base_url: None,
            stt_model: "whisper-1".into(),
            tts_model: "tts-1".into(),
            tts_voice: "alloy".into(),
            tts_formats: vec!["mp3".into()],
            streaming_tts_formats: if streaming {
                vec!["mp3".into()]
            } else {
                vec![]
            },
            supports_separate_providers: false,
            separate_providers: false,
            stt_configured: true,
            tts_configured: true,
            stt_base_url: None,
            tts_base_url: None,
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
            "Eraser must appear on a2 because preceding assistant message a1 in the same turn has technical parts"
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

        // Clicking eraser on a2 opens turn-wide confirmation (1 tool + 1 reasoning from a1)
        // and confirming prunes a1's technical parts.
        activate_inline(&mut rt, "prune-message-a2");
        assert!(
            rt.state
                .transcript_display
                .messages
                .confirmation_open(&rt.state.input_scope),
            "turn-wide eraser must open confirmation dialog"
        );
        assert!(
            rt.elements().iter().any(|el| {
                el.text.as_deref().is_some_and(|txt| {
                    txt.contains("Tool outputs: 1") && txt.contains("reasoning blocks: 1")
                })
            }),
            "confirmation dialog must display turn-wide tool/reasoning counts"
        );
        click(&mut rt, "file-decision-confirm");
        received(&mut rt, "turn-wide prune dispatch", |s| {
            s.transcript_display.messages.pending()
        })
        .await;
        let preview = http.accept().await;
        assert_eq!(
            preview.body,
            json!({"sessionID":"session","messageID":"a1"})
        );
        preview
            .reply(
                200,
                json!({
                    "status":"preview",
                    "liveMutation":true,
                    "revision":"1".repeat(64),
                    "parts":[
                        {"index":0,"type":"reasoning","bytes":16},
                        {"index":1,"type":"tool","bytes":24}
                    ]
                }),
            )
            .await;
        let read_a1 = http.accept().await;
        assert!(
            read_a1
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/message/a1 ")
        );
        read_a1
            .reply(
                200,
                json!({
                    "data": {
                        "id":"a1",
                        "type":"assistant",
                        "time":{"completed":1},
                        "content":[
                            {"type":"reasoning","text":"Inspecting files"},
                            {"type":"tool","name":"read","id":"call_1","state":{"status":"completed"}}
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
                "messageID":"a1",
                "revision":"1".repeat(64),
                "indexes":[0, 1]
            })
        );
        prune
            .reply(
                200,
                json!({"status":"pruned","messageID":"a1","revision":"2".repeat(64),"removedCount":2}),
            )
            .await;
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
