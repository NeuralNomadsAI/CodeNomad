use super::*;
use crate::files::test_http::Http;

#[test]
fn audit_chat_narrow_copy_preserves_native_id_containing_segment_delimiter() {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut s = state(&backend);
    s.messages[1] = crate::history::decode_message(&json!({
        "id":"prompt-seg-retry","type":"user","text":"Retry this prompt"
    }))
    .unwrap()
    .into();
    let mut rt = runtime(s);
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    rt.set_viewport((260.0, 900.0), 1.0);
    settle(&mut rt);
    activate_inline(&mut rt, "message-actions-prompt-seg-retry:trigger");
    activate_inline(&mut rt, "message-actions-prompt-seg-retry:item:copy");
    rt.update_if(poll);
    assert_eq!(clipboard.text().unwrap().as_str(), "Retry this prompt");
}

/// The window that ends at `state`'s reply.
fn window() -> serde_json::Value {
    json!([{"id":"prompt","type":"user","text":"Original **prompt**"}, answer()])
}

#[test]
fn copy_omits_technical_parts_and_prune_reports_missing_route() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut rt = runtime(state(&http.backend));
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        click(&mut rt, "copy-message-answer");
        assert_eq!(
            clipboard.text().unwrap().as_str(),
            "First **paragraph**.\n\nSecond paragraph."
        );
        assert!(rt.find("fork-message-prompt").is_some());
        assert!(rt.find("revert-message-prompt").is_some());
        assert!(rt.find("fork-message-answer").is_some());
        assert!(rt.find("revert-message-answer").is_none());
        activate_inline(&mut rt, "prune-message-answer");
        received(&mut rt, "prune dispatch", |s| {
            s.transcript_display.messages.pending()
        })
        .await;
        let waiting = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("prune-message-answer"))
            .expect("prune button while previewing");
        assert_eq!(
            waiting.label.as_deref(),
            Some("Deleting..."),
            "PreviewPrune in flight must expose wait indicator label"
        );
        assert!(
            !waiting.focusable,
            "PreviewPrune in flight must disable the prune button"
        );
        serve_response(&http, window(), &[(&answer(), serde_json::Value::Null)]).await;
        let preview = http.accept().await;
        assert!(
            preview
                .header
                .starts_with("POST /api/workspaces/owned/session-pruning/preview ")
        );
        preview.reply(404, json!({"error":"not found"})).await;
        received(&mut rt, "localized 404", |s| {
            s.transcript_display
                .messages
                .error_dialog_open(&s.input_scope)
        })
        .await;
        assert!(
            rt.state
                .transcript_display
                .messages
                .modal_open(&rt.state.input_scope)
        );
        assert!(rt.elements().iter().any(|e| e.role == "alertdialog"));
        assert!(rt.elements().iter().any(|e| e.role == "alert"
            && e.text.as_deref() == Some("This server doesn’t support this action.")));
        assert!(!rt.state.transcript_display.messages.pending());
        // Global shortcuts must stay blocked while the error dialog is open.
        assert!(crate::shell::shortcuts::occludes_preview(&rt.state));
        rt.key(KeyEvent {
            key: Key::Text("k".into()),
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
        });
        rt.frame(0.016);
        assert!(
            !crate::shell::command_palette::is_open(&rt.state),
            "global shortcuts must be blocked while message action error dialog is open"
        );
        rt.key(Key::Escape.into());
        settle(&mut rt);
        assert!(
            !rt.state
                .transcript_display
                .messages
                .modal_open(&rt.state.input_scope)
        );
        let focused = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key);
        assert_eq!(
            focused.as_deref(),
            Some("prune-message-answer"),
            "dismissing error dialog with Escape must return focus to the trigger button"
        );
        http.quiet().await;
    });
}

#[test]
fn narrow_prune_dialogs_return_focus_to_the_invoking_segment() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = state(&http.backend);
        crate::settings::fixture_transcript(
            &mut s,
            json!({"toolGroupVisibility":"expanded","showThinkingBlocks":true}),
        );
        let mut rt = runtime(s);
        rt.set_viewport((260.0, 900.0), 1.0);
        settle(&mut rt);
        let segment_menu = "message-actions-answer-seg-1";
        let trigger = format!("{segment_menu}:trigger");
        let action = format!("{segment_menu}:item:delete-technical-parts");
        for preview_succeeds in [true, false] {
            activate_inline(&mut rt, &trigger);
            activate_inline(&mut rt, &action);
            received(&mut rt, "prune preview dispatch", |s| {
                s.transcript_display.messages.pending()
            })
            .await;
            serve_response(&http, window(), &[(&answer(), serde_json::Value::Null)]).await;
            let preview = http.accept().await;
            if preview_succeeds {
                preview
                    .reply(
                        200,
                        json!({
                            "status":"preview","liveMutation":true,"revision":"a".repeat(64),
                            "parts":[{"index":1,"type":"tool","bytes":32},
                                {"index":2,"type":"tool","bytes":32},
                                {"index":3,"type":"reasoning","bytes":32}]
                        }),
                    )
                    .await;
            } else {
                preview.reply(404, json!({"error":"not found"})).await;
            }
            received(&mut rt, "prune dialog", |s| {
                s.transcript_display.messages.modal_open(&s.input_scope)
            })
            .await;
            rt.key(Key::Escape.into());
            settle(&mut rt);
            assert!(
                !rt.state
                    .transcript_display
                    .messages
                    .modal_open(&rt.state.input_scope)
            );
            assert_eq!(rt.presented_focus_key(), Some(trigger.as_str()));
        }
        http.quiet().await;
    });
}

#[test]
fn a_later_speech_error_waits_for_the_open_pruning_dialog_to_close() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut rt = runtime(state(&http.backend));
        rt.update(|s, _| {
            s.transcript_display.messages.set_error(
                &s.input_scope,
                "messagePart.actions.deleteFailedTitle",
                "messagePart.actions.deleteFailedMessage",
                Some(ReturnFocus::Message {
                    action: "prune",
                    segment: "answer".into(),
                }),
            );
        });
        settle(&mut rt);
        rt.update(|s, _| {
            s.transcript_display.messages.set_error(
                &s.input_scope,
                "messageItem.actions.speak.error.title",
                "messageItem.actions.speak.error.generate",
                None,
            );
        });
        settle(&mut rt);
        let alert = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("message-action-error"))
                .and_then(|e| e.text)
        };
        assert_eq!(alert(&rt).as_deref(), Some("Failed to delete item"));
        rt.key(Key::Escape.into());
        settle(&mut rt);
        assert!(alert(&rt).is_some());
        assert_ne!(alert(&rt).as_deref(), Some("Failed to delete item"));
        rt.key(Key::Escape.into());
        settle(&mut rt);
        assert!(alert(&rt).is_none());
        assert_eq!(rt.presented_focus_key(), Some("prune-message-answer"));
    });
}

#[test]
fn part_delete_shows_wait_indicator_on_part_button_only_and_speech_error_opens_dialog() {
    use codenomad_client::settings::speech::SpeechCapabilities;

    let _playback = crate::platform::speech::playback::mock_playback(true);
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = state(&http.backend);
        s.composer.picker.bind(http.backend.clone());
        s.composer.voice.fixture_capabilities(SpeechCapabilities {
            available: true,
            configured: true,
            provider: "openai".into(),
            supports_stt: true,
            supports_live_stt: false,
            supports_tts: true,
            supports_streaming_tts: true,
            stt_model: "whisper-1".into(),
            tts_model: "tts-1".into(),
            tts_voice: "alloy".into(),
            tts_formats: vec!["mp3".into()],
            streaming_tts_formats: vec!["mp3".into()],
            stt_configured: true,
            tts_configured: true,
            sound_providers: Vec::new(),
            stt_provider: None,
            tts_provider: None,
            voice_conversation: None,
            desktop_voice_conversation_engine: false,
            desktop_live_voice_consents: Default::default(),
            direct_call_conversations: false,
            live_voice_updates: false,
        });
        crate::settings::fixture_transcript(
            &mut s,
            json!({"toolGroupVisibility":"expanded","showThinkingBlocks":true}),
        );
        let mut rt = runtime(s);
        let delete_key = format!("delete-{}", crate::chat::tools::tool_key("answer", "call"));
        let group_key = format!(
            "delete-group-{}",
            crate::chat::tools::tool_key("answer", "call")
        );
        activate_inline(&mut rt, &delete_key);
        received(&mut rt, "part delete dispatch", |s| {
            s.transcript_display.messages.pending()
        })
        .await;
        assert!(
            !rt.state.transcript_display.messages.pruning("answer"),
            "individual part delete must not put message-level header eraser button into loading state"
        );
        let header_prune = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("prune-message-answer"))
            .expect("header prune button while deleting single part");
        assert_ne!(header_prune.label.as_deref(), Some("Deleting..."));
        let group_btn = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(group_key.as_str()))
            .expect("group delete button while deleting an individual part");
        assert_ne!(group_btn.label.as_deref(), Some("Deleting..."));
        let part_btn = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(delete_key.as_str()))
            .expect("part delete button while deleting");
        assert_eq!(part_btn.label.as_deref(), Some("Deleting..."));
        assert!(!part_btn.focusable);
        let req = http.accept().await;
        req.reply(500, json!({"error":"boom"})).await;
        received(&mut rt, "part delete failure dialog", |s| {
            s.transcript_display
                .messages
                .error_dialog_open(&s.input_scope)
        })
        .await;
        assert_eq!(
            crate::chat::anchors::visible_rows(&rt.state)
                .last()
                .unwrap()
                .id,
            "answer"
        );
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
        assert!(
            rt.elements().iter().any(|e| {
                e.role == "alert" && e.text.as_deref() == Some("Failed to delete item")
            })
        );
        rt.key(Key::Enter.into());
        settle(&mut rt);
        assert!(
            !rt.state
                .transcript_display
                .messages
                .error_dialog_open(&rt.state.input_scope),
            "Enter must dismiss error dialog"
        );
        let focused = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key);
        assert_eq!(
            focused.as_deref(),
            Some(delete_key.as_str()),
            "dismissing part-delete error dialog with Enter must return focus to the part button"
        );

        // Verify speech errors surface through the modal error dialog rather than being swallowed.
        activate_inline(&mut rt, "speak-message-answer");
        let tts = http.accept().await;
        assert!(
            tts.header.contains("/speech"),
            "unexpected TTS request: {}",
            tts.header
        );
        tts.reply(501, json!({"error":"not configured"})).await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                rt.update_if(|s, tx| crate::chat::speech::poll(s) | poll(s, tx));
                rt.frame(0.02);
                if rt
                    .state
                    .transcript_display
                    .messages
                    .error_dialog_open(&rt.state.input_scope)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("speech error dialog");
        assert!(
            rt.elements().iter().any(|e| e.role == "alertdialog"),
            "speech error must open alertdialog"
        );
        click(&mut rt, "message-action-error-ok");
        assert!(
            !rt.state
                .transcript_display
                .messages
                .error_dialog_open(&rt.state.input_scope)
        );
        http.quiet().await;
    });
}
