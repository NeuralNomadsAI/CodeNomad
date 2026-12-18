use super::*;
use crate::files::test_http::Http;

#[test]
fn review_actions_palette_undo_targets_last_visible_prompt() {
    platform::block_on(filtered_undo(false, UndoCase::Confirmed));
}

#[test]
fn review_actions_slash_undo_targets_last_visible_prompt() {
    platform::block_on(filtered_undo(true, UndoCase::Confirmed));
}

#[test]
fn review_actions_scope_change_during_boundary_read_stops_both_undo_paths() {
    for slash in [false, true] {
        platform::block_on(filtered_undo(slash, UndoCase::Revoked));
    }
}

#[test]
fn review_actions_undo_refuses_changed_or_unknown_off_page_boundary() {
    for case in [UndoCase::Changed, UndoCase::Unknown] {
        platform::block_on(filtered_undo(false, case));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum UndoCase {
    Confirmed,
    Revoked,
    Changed,
    Unknown,
}

async fn filtered_undo(slash: bool, case: UndoCase) {
    use crate::{composer, files::test_http::wait, shell::command_palette};
    let http = Http::new().await;
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    s.composer.picker.bind(http.backend.clone());
    let owner = &mut s.transcript_display.messages;
    owner.backend = Some(http.backend.clone());
    owner.boundary = Some("msg_b".into());
    owner.boundary_confirmed = case != UndoCase::Unknown;
    // The broker already excluded msg_b and later rows in native sequence order.
    s.messages = crate::history::decode(json!({
        "status":"window","latest":true,"older":null,"newer":null,
        "messages":[
            {"id":"msg_a","type":"user","text":"Earlier","time":{"created":1}},
            {"id":"msg_z","type":"user","text":"Last visible","time":{"created":2}}
        ]
    }))
    .unwrap()
    .rows;
    let (wake, settled) = bounded(1);
    s.wake = std::sync::Arc::new(move || {
        let _ = wake.try_send(());
    });
    let mut rt = Runtime::new(s, |_, _| rune::el(), (800., 600.), Env::new(false, 1.));
    rt.update(|s, tx| {
        if slash {
            s.draft.replace_text("/undo");
            composer::send(s, tx, false);
            assert!(s.composer.builtin_slash.pending());
        } else {
            command_palette::run_undo(s, tx);
        }
    });
    let session = http.accept().await;
    assert!(
        session
            .header
            .starts_with("GET /workspaces/owned/instance/api/session/session ")
    );
    if case == UndoCase::Revoked {
        rt.update(|s, _| {
            s.renew_scope();
            s.draft.replace_text("another session");
        });
        session.disconnected().await;
    } else {
        let boundary = if case == UndoCase::Changed {
            json!(null)
        } else {
            json!({"messageID":"msg_b"})
        };
        session
            .reply(200, json!({"data":{"id":"session","revert":boundary}}))
            .await;
    }
    let next = platform::reads::cancellable(&settled, http.accept()).await;
    if case != UndoCase::Confirmed {
        assert!(
            next.is_none(),
            "undo dispatched without authority (slash={slash})"
        );
    } else {
        let stage = next.expect("undo skipped the last visible prompt");
        assert!(
            stage
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/revert/stage ")
        );
        assert_eq!(stage.body, json!({"messageID":"msg_z"}));
        stage
            .reply(200, json!({"data":{"messageID":"msg_z"}}))
            .await;
        wait(settled.recv()).await.unwrap();
    }
    if slash {
        rt.update_if(composer::slash_builtin::poll);
    } else {
        rt.update_if(command_palette::poll);
    }
    let expected = match case {
        UndoCase::Revoked => "another session",
        UndoCase::Confirmed => "Last visible",
        UndoCase::Changed | UndoCase::Unknown => "",
    };
    assert_eq!(rt.state.draft.text, expected, "slash={slash}");
}

#[test]
fn review_actions_revoked_edit_does_not_interrupt_after_busy_stage() {
    platform::block_on(async {
        for last in ["stage", "interrupt", "wait"] {
            let http = Http::new().await;
            let mut s = state(&http.backend);
            let (wake, settled) = bounded(1);
            s.wake = std::sync::Arc::new(move || {
                let _ = wake.try_send(());
            });
            let prompt = s.messages[0].clone();
            start(&mut s, Intent::Edit(prompt), None);
            let stage = http.accept().await;
            assert!(
                stage.header.starts_with(
                    "POST /workspaces/owned/instance/api/session/session/revert/stage "
                )
            );
            assert_eq!(stage.body, json!({"messageID":"prompt"}));
            if last == "stage" {
                s.renew_scope();
            }
            assert!(settled.is_empty());
            stage
                .reply(
                    409,
                    json!({"_tag":"SessionBusyError","sessionID":"session","message":"busy"}),
                )
                .await;
            if last != "stage" {
                for step in ["interrupt", "wait"] {
                    let request = http.accept().await;
                    assert!(
                        request
                            .header
                            .contains(&format!("/session/session/{step} "))
                    );
                    if last == step {
                        s.renew_scope();
                    }
                    assert!(settled.is_empty());
                    request.reply(204, json!(null)).await;
                    if last == step {
                        break;
                    }
                }
            }
            // Race settlement against the next request, before UI polling can refresh the boundary.
            if let Some(next) = platform::reads::cancellable(&settled, http.accept()).await {
                let route = next.header.lines().next().unwrap();
                panic!("revoked edit dispatched {route} after a late {last} response");
            }
        }
    });
}

#[test]
fn review_actions_redirected_stage_cannot_replace_the_draft() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = state(&http.backend);
        s.draft.replace_text("unsent");
        let mut rt = runtime(s);
        activate_inline(&mut rt, "revert-message-prompt");
        let stage = http.accept().await;
        assert!(
            stage
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/revert/stage ")
        );
        assert_eq!(stage.body, json!({"messageID":"prompt"}));
        let receipt = br#"{"data":{"messageID":"prompt"}}"#;
        stage
            .send(
                &format!(
                    "HTTP/1.1 302 Found\r\nLocation: /redirected\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    receipt.len()
                ),
                receipt,
            )
            .await;
        received(&mut rt, "stage settled", |s| {
            !s.transcript_display.messages.pending()
        })
        .await;
        assert_eq!(
            rt.state.draft.text, "unsent",
            "HTTP 302 accepted as a stage receipt"
        );
        let actions = &rt.state.transcript_display.messages;
        assert!(actions.boundary.is_none());
        assert!(actions.error_dialog_open(&rt.state.input_scope));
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
        assert_eq!(
            crate::chat::anchors::visible_rows(&rt.state)
                .last()
                .unwrap()
                .id,
            "answer"
        );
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
fn edit_and_restore_use_native_revert_with_both_bench_meta_responses() {
    platform::block_on(async {
        for fixture in [
            include_str!("../../../../fixtures/launch-meta-ts.json"),
            include_str!("../../../../fixtures/launch-meta-rs.json"),
        ] {
            exercise_revert(serde_json::from_str(fixture).unwrap()).await;
        }
    });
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
                let prompt = s.messages[0].clone();
                start(s, Intent::Edit(prompt), None);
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
            let prompt = s.messages[0].clone();
            start(s, Intent::Edit(prompt), None);
        });
        let stage = http.accept().await;
        stage
            .reply(200, json!({"data":{"messageID":"prompt"}}))
            .await;
        received(&mut rt, "edit settled", |s| {
            !s.transcript_display.messages.pending()
        })
        .await;
        assert_eq!(rt.state.draft.text, "Original **prompt**");
        assert!(
            rt.state.composer.recall.is_none(),
            "loading a reverted message for editing must clear stale recall state"
        );
        assert!(rt.state.composer.builtin_slash.notice.is_none());
    });
}
