use super::*;
use crate::files::test_http::Http;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

fn state(backend: &Backend) -> State {
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.transcript_display.messages.backend = Some(backend.clone());
    s.messages = [
        json!({"id":"prompt","type":"user","text":"Original **prompt**"}),
        json!({"id":"answer","type":"assistant","time":{"completed":1},"content":[
            {"type":"text","text":"First **paragraph**."},
            {"type":"tool","name":"read","id":"call","state":{"status":"completed"}},
            {"type":"tool","name":"read","id":"next","state":{"status":"completed"}},
            {"type":"reasoning","text":"Private reasoning"},
            {"type":"text","text":"Second paragraph."}
        ]}),
    ]
    .iter()
    .map(|row| crate::history::decode_message(row).unwrap().into())
    .collect();
    s
}

fn runtime(s: State) -> Runtime<State> {
    let mut rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (1000.0, 900.0),
        Env::new(false, 1.0),
    );
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..16 {
        rt.frame(0.02);
    }
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

async fn received(rt: &mut Runtime<State>, name: &str, stop: impl Fn(&State) -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            rt.update_if(poll);
            rt.frame(0.02);
            if stop(&rt.state) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing {name}"));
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
fn while_the_session_runs_fork_and_revert_stay_enabled_and_prune_hides() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = state(&http.backend);
        s.phase = Phase::Streaming;
        // The reply still being written, and a sent message only the inbox holds so far.
        s.messages.extend(
            [
                json!({"id":"sent","type":"user","text":"Queued"}),
                json!({"id":"live","type":"assistant","content":[{"type":"text","text":"Writing"}]}),
            ]
            .iter()
            .map(|row| crate::history::decode_message(row).unwrap().into()),
        );
        s.composer.record_optimistic("sent".into());
        let mut rt = runtime(s);
        let enabled = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .focusable
        };
        // Forking and reverting stay available while running (revert interrupts busy turns);
        // pruning hides until idle since OpenCode's claim-fence refuses writes mid-turn.
        assert!(enabled(&rt, "fork-message-prompt"));
        assert!(enabled(&rt, "fork-message-answer"));
        assert!(enabled(&rt, "revert-message-prompt"));
        assert!(rt.find("prune-message-answer").is_none());
        assert!(rt.find("fork-message-live").is_none());
        assert!(rt.find("fork-message-sent").is_none());
        let before = rt.state.notifications.navigation_ticket();
        activate_inline(&mut rt, "fork-message-prompt");
        received(&mut rt, "fork dispatch", |s| {
            s.transcript_display.messages.pending()
        })
        .await;
        // Forking is a navigation: an activation older than it is superseded.
        assert_eq!(rt.state.notifications.navigation_ticket(), before + 1);
        let page = http.accept().await;
        assert!(page.header.starts_with(
            "GET /workspaces/owned/instance/api/session/session/message?limit=200&order=desc "
        ));
        page.reply(
            200,
            json!({"data":[{"id":"answer","type":"assistant"},{"id":"prompt","type":"user"}]}),
        )
        .await;
        let fork = http.accept().await;
        assert!(
            fork.header
                .starts_with("POST /workspaces/owned/instance/api/session/session/fork ")
        );
        assert_eq!(fork.body, json!({"before":"answer"}));
        assert!(rt.state.phase == Phase::Streaming);
        // The receipt goes to launcher::choose_after, whose own test covers opening it.
        fork.reply(200, json!({"data":{"id":"new","fork":{"sessionID":"session","boundary":{"type":"before","messageID":"answer"}}}})).await;
        received(&mut rt, "fork receipt", |s| {
            !s.transcript_display.messages.pending()
        })
        .await;
        assert!(
            !rt.state
                .transcript_display
                .messages
                .error_dialog_open(&rt.state.input_scope)
        );
        // Revert during streaming with a non-empty composer draft interrupts a SessionBusyError,
        // waits for idle, retries staging, and replaces the composer text.
        rt.update(|s, _| s.draft.replace_text("Existing unsent draft"));
        settle(&mut rt);
        activate_inline(&mut rt, "revert-message-prompt");
        received(&mut rt, "busy revert dispatch", |s| {
            s.transcript_display.messages.pending()
        })
        .await;
        let first_stage = http.accept().await;
        assert!(
            first_stage
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/revert/stage ")
        );
        assert_eq!(first_stage.body, json!({"messageID":"prompt"}));
        first_stage
            .reply(
                409,
                json!({"_tag":"SessionBusyError","sessionID":"session","message":"busy"}),
            )
            .await;
        let interrupt = http.accept().await;
        assert!(
            interrupt
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/interrupt ")
        );
        assert_eq!(interrupt.body, json!({"resume":false}));
        interrupt.reply(204, json!(null)).await;
        let wait = http.accept().await;
        assert!(
            wait.header.starts_with(
                "POST /workspaces/owned/instance/api/experimental/session/session/wait "
            )
        );
        wait.reply(204, json!(null)).await;
        let retry_stage = http.accept().await;
        assert!(
            retry_stage
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/revert/stage ")
        );
        assert_eq!(retry_stage.body, json!({"messageID":"prompt"}));
        retry_stage
            .reply(200, json!({"data":{"messageID":"prompt"}}))
            .await;
        received(&mut rt, "busy revert replaces draft", |s| {
            !s.transcript_display.messages.pending() && s.draft.text == "Original **prompt**"
        })
        .await;
        let revert_read = http.accept().await;
        assert!(
            revert_read
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
        );
        revert_read
            .reply(
                200,
                json!({"data":{"id":"session","revert":{"messageID":"prompt"}}}),
            )
            .await;
        received(&mut rt, "busy revert confirmed", |s| {
            s.transcript_display.messages.can_restore()
        })
        .await;
        http.quiet().await;
    });
}

#[test]
fn non_busy_conflict_on_revert_does_not_interrupt_session() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut rt = runtime(state(&http.backend));
        activate_inline(&mut rt, "revert-message-prompt");
        received(&mut rt, "revert dispatch", |s| {
            s.transcript_display.messages.pending()
        })
        .await;
        let stage = http.accept().await;
        assert!(
            stage
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/revert/stage ")
        );
        stage
            .reply(409, json!({"_tag":"ConflictError","message":"stale state"}))
            .await;
        received(&mut rt, "conflict error dialog", |s| {
            s.transcript_display
                .messages
                .error_dialog_open(&s.input_scope)
        })
        .await;
        let revert_read = http.accept().await;
        assert!(
            revert_read
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
        );
        revert_read
            .reply(200, json!({"data":{"id":"session","revert":null}}))
            .await;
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
            let preview = http.accept().await;
            if preview_succeeds {
                preview
                    .reply(
                        200,
                        json!({
                            "status":"preview","liveMutation":true,"revision":"a".repeat(64),
                            "parts":[{"index":1,"type":"tool","bytes":32}]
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
            supports_tts: true,
            supports_streaming_tts: true,
            base_url: None,
            stt_model: "whisper-1".into(),
            tts_model: "tts-1".into(),
            tts_voice: "alloy".into(),
            tts_formats: vec!["mp3".into()],
            streaming_tts_formats: vec!["mp3".into()],
            supports_separate_providers: false,
            separate_providers: false,
            stt_configured: true,
            tts_configured: true,
            stt_base_url: None,
            tts_base_url: None,
            voice_conversation: None,
            desktop_voice_conversation_engine: false,
            desktop_live_voice_consent_gemini: None,
            desktop_live_voice_consent_openai: None,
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

#[test]
fn edit_and_restore_use_native_revert_with_both_bench_meta_responses() {
    platform::block_on(async {
        for fixture in [
            include_str!("../../../fixtures/launch-meta-ts.json"),
            include_str!("../../../fixtures/launch-meta-rs.json"),
        ] {
            exercise_revert(serde_json::from_str(fixture).unwrap()).await;
        }
    });
}

#[test]
fn failed_revert_revalidation_does_not_restore_mutation_authority() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut rt = runtime(state(&http.backend));
        rt.state
            .transcript_display
            .messages
            .fixture_set_boundary(Some("prompt"));
        assert!(rt.state.transcript_display.messages.can_restore());
        rt.state.transcript_display.messages.invalidate_boundary();
        rt.update_if(poll);
        http.accept().await.reply(503, json!({})).await;
        received(&mut rt, "failed boundary read", |s| {
            s.transcript_display.messages.read.is_none()
        })
        .await;
        assert!(rt.state.transcript_display.messages.has_restore());
        assert!(!rt.state.transcript_display.messages.can_restore());
    });
}

fn activate_inline(rt: &mut Runtime<State>, key: &str) {
    rt.update(|_, tx| tx.focus(key.to_owned(), true));
    settle(rt);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.key.as_deref() == Some(key)),
        "expected {key} to receive keyboard focus"
    );
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(rt);
}

async fn exercise_revert(meta: serde_json::Value) {
    let http = Http::new().await;
    let backend = http.backend.clone();
    let identity = tokio::spawn(async move { backend.server_id().await.unwrap() });
    let request = http.accept().await;
    assert!(request.header.starts_with("GET /api/meta "));
    request.reply(200, meta).await;
    assert_eq!(identity.await.unwrap(), "<fixture>");
    let mut rt = runtime(state(&http.backend));
    activate_inline(&mut rt, "revert-message-prompt");
    received(&mut rt, "edit dispatch", |s| {
        s.transcript_display.messages.job.is_some()
    })
    .await;
    let stage = http.accept().await;
    assert!(
        stage
            .header
            .starts_with("POST /workspaces/owned/instance/api/session/session/revert/stage ")
    );
    assert_eq!(stage.body, json!({"messageID":"prompt"}));
    assert!(rt.state.draft.text.is_empty());
    stage
        .reply(200, json!({"data":{"messageID":"prompt"}}))
        .await;
    received(&mut rt, "prefilled draft", |s| {
        s.draft.text == "Original **prompt**"
    })
    .await;
    let info = http.accept().await;
    assert!(
        info.header
            .starts_with("GET /workspaces/owned/instance/api/session/session ")
    );
    info.reply(
        200,
        json!({"data":{"id":"session","revert":{"messageID":"prompt"}}}),
    )
    .await;
    received(&mut rt, "confirmed revert", |s| {
        s.transcript_display.messages.can_restore()
    })
    .await;
    settle(&mut rt);
    assert!(rt.find("copy-message-answer").is_none());
    click(&mut rt, "restore-message-history");
    assert!(
        rt.state.transcript_display.messages.job.is_some(),
        "restore button dispatches its action"
    );
    let clear = http.accept().await;
    assert!(
        clear
            .header
            .starts_with("DELETE /workspaces/owned/instance/api/session/session/revert ")
    );
    clear.reply(204, json!(null)).await;
    received(&mut rt, "restore reconciliation", |s| {
        s.transcript_display.messages.read.is_some()
    })
    .await;
    http.accept()
        .await
        .reply(200, json!({"data":{"id":"session"}}))
        .await;
    received(&mut rt, "cleared revert", |s| {
        s.transcript_display.messages.read.is_none()
    })
    .await;
    assert!(rt.find("restore-message-history").is_none());
    assert_eq!(rt.state.draft.text.as_str(), "");
}

#[test]
fn restore_preserves_user_edited_draft_after_revert() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut rt = runtime(state(&http.backend));
        activate_inline(&mut rt, "revert-message-prompt");
        received(&mut rt, "edit dispatch", |s| {
            s.transcript_display.messages.job.is_some()
        })
        .await;
        let stage = http.accept().await;
        stage
            .reply(200, json!({"data":{"messageID":"prompt"}}))
            .await;
        received(&mut rt, "prefilled draft", |s| {
            s.draft.text == "Original **prompt**"
        })
        .await;
        http.accept()
            .await
            .reply(
                200,
                json!({"data":{"id":"session","revert":{"messageID":"prompt"}}}),
            )
            .await;
        received(&mut rt, "confirmed revert", |s| {
            s.transcript_display.messages.can_restore()
        })
        .await;
        settle(&mut rt);

        rt.update(|s, tx| {
            s.draft.replace_text("Original **prompt** edited");
            crate::composer::view::changed(s, tx);
        });
        settle(&mut rt);
        click(&mut rt, "restore-message-history");
        let clear = http.accept().await;
        assert!(
            clear
                .header
                .starts_with("DELETE /workspaces/owned/instance/api/session/session/revert ")
        );
        clear.reply(204, json!(null)).await;
        received(&mut rt, "restore reconciliation", |s| {
            s.transcript_display.messages.read.is_some()
        })
        .await;
        http.accept()
            .await
            .reply(200, json!({"data":{"id":"session"}}))
            .await;
        received(&mut rt, "cleared revert", |s| {
            s.transcript_display.messages.read.is_none()
        })
        .await;
        assert_eq!(rt.state.draft.text.as_str(), "Original **prompt** edited");
    });
}

#[test]
fn late_edit_receipt_preserves_new_draft_and_ignores_a_rotated_input_scope() {
    platform::block_on(async {
        let http = Http::new().await;
        for switch in [false, true] {
            let mut rt = runtime(state(&http.backend));
            rt.update(|s, _| {
                start(
                    s,
                    Intent::Edit {
                        id: "prompt".into(),
                        text: "Original".into(),
                    },
                    None,
                );
            });
            let stage = http.accept().await;
            rt.update(|s, _| {
                if switch {
                    s.renew_scope();
                } else {
                    s.draft.replace_text("Already typing");
                }
            });
            stage
                .reply(200, json!({"data":{"messageID":"prompt"}}))
                .await;
            received(&mut rt, "settled edit", |s| {
                !s.transcript_display.messages.pending()
            })
            .await;
            assert_eq!(
                rt.state.draft.text.as_str(),
                if switch { "" } else { "Already typing" }
            );
            assert_eq!(
                rt.state.transcript_display.messages.boundary.as_deref(),
                (!switch).then_some("prompt")
            );
            http.accept()
                .await
                .reply(
                    200,
                    json!({"data":{"id":"session","revert":{"messageID":"prompt"}}}),
                )
                .await;
        }
    });
}

#[test]
fn fork_uses_the_native_successor_and_prune_sends_only_confirmed_indexes() {
    platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let exercise = tokio::spawn(async move {
            let (keep, cancel) = bounded(1);
            let fork = backend.fork_after_message("prompt", &cancel).await.unwrap();
            drop(keep);
            assert_eq!(fork, "new");
            let preview = backend.preview_message_prune("answer").await.unwrap();
            assert_eq!(preview.counts(), (1, 1));
            backend.prune_message(preview).await.unwrap();
        });
        let respond = async {
            let page = http.accept().await;
            assert!(page.header.starts_with(
                "GET /workspaces/owned/instance/api/session/session/message?limit=200&order=desc "
            ));
            page.reply(
                200,
                json!({"data":[{"id":"hidden","type":"system"},{"id":"prompt","type":"user"}]}),
            )
            .await;
            let fork = http.accept().await;
            assert!(
                fork.header
                    .starts_with("POST /workspaces/owned/instance/api/session/session/fork ")
            );
            assert_eq!(fork.body, json!({"before":"hidden"}));
            fork.reply(200, json!({"data":{"id":"new","fork":{"sessionID":"session","boundary":{"type":"before","messageID":"hidden"}}}})).await;
            let preview = http.accept().await;
            assert!(
                preview
                    .header
                    .starts_with("POST /api/workspaces/owned/session-pruning/preview ")
            );
            assert_eq!(
                preview.body,
                json!({"sessionID":"session","messageID":"answer"})
            );
            let revision = "a".repeat(64);
            preview.reply(200, json!({"status":"preview","liveMutation":true,"revision":revision,
                "parts":[{"index":5,"type":"tool","bytes":20},{"index":2,"type":"reasoning","bytes":10}]})).await;
            let prune = http.accept().await;
            assert!(
                prune
                    .header
                    .starts_with("POST /api/workspaces/owned/session-pruning/prune ")
            );
            assert_eq!(
                prune.body,
                json!({"sessionID":"session","messageID":"answer","revision":"a".repeat(64),"indexes":[2,5]})
            );
            prune.reply(200, json!({"status":"pruned","messageID":"answer","revision":"b".repeat(64),"removedCount":2})).await;
        };
        respond.await;
        exercise.await.unwrap();
    });
}

#[test]
fn an_append_racing_the_tail_fork_deletes_only_the_created_copy() {
    platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let attempt = tokio::spawn(async move {
            let (_keep, cancel) = bounded(1);
            backend.fork_after_message("prompt", &cancel).await
        });
        let latest = http.accept().await;
        assert!(
            latest
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/message?")
        );
        latest
            .reply(200, json!({"data":[{"id":"prompt","type":"user"}]}))
            .await;
        let fork = http.accept().await;
        assert!(
            fork.header
                .starts_with("POST /workspaces/owned/instance/api/session/session/fork ")
        );
        assert_eq!(fork.body, json!({}));
        fork.reply(200, json!({"data":{"id":"copy","fork":{"sessionID":"session","boundary":{"type":"through","messageID":"appended"}}}})).await;
        let remove = http.accept().await;
        assert!(
            remove
                .header
                .starts_with("DELETE /workspaces/owned/instance/api/session/copy ")
        );
        remove.reply(204, json!(null)).await;
        assert_eq!(
            attempt.await.unwrap().unwrap_err().to_string(),
            "fork boundary changed"
        );
        http.quiet().await;
    });
}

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
            desktop_live_voice_consent_gemini: None,
            desktop_live_voice_consent_openai: None,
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

#[test]
fn edit_outcome_clears_stale_recall_cursor_and_slash_notice() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut rt = runtime(state(&http.backend));
        rt.update(|s, tx| {
            s.draft = rune::edit::TextEdit::new("unsent draft");
            assert!(crate::composer::recall::fixture_record(
                s,
                "older entry".into(),
                false,
                crate::workspace::memory_budget::Limits::DEFAULT,
            ));
            assert!(crate::composer::recall::step(s, true, true, tx));
            assert!(s.composer.recall.is_some());
            s.composer.builtin_slash.notice = Some("old slash error".into());
            start(
                s,
                Intent::Edit {
                    id: "prompt".into(),
                    text: "Edited transcript prompt".into(),
                },
                None,
            );
        });
        let stage = http.accept().await;
        stage
            .reply(200, json!({"data":{"messageID":"prompt"}}))
            .await;
        received(&mut rt, "edit settled", |s| {
            !s.transcript_display.messages.pending()
        })
        .await;
        assert_eq!(rt.state.draft.text, "Edited transcript prompt");
        assert!(
            rt.state.composer.recall.is_none(),
            "loading a reverted message for editing must clear stale recall state"
        );
        assert!(rt.state.composer.builtin_slash.notice.is_none());
    });
}
