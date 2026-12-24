use super::*;
use crate::files::test_http::Http;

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
        assert_eq!(rt.state.forks.pending(), 1);
        // Forking is a navigation: an activation older than it is superseded.
        assert_eq!(rt.state.notifications.navigation_ticket(), before + 1);
        let fork = sent_fork(&http, Some("answer")).await;
        assert_eq!(fork.body, json!({"before":"answer"}));
        assert!(rt.state.phase == Phase::Streaming);
        // The button shows the copy running: a second click makes no second copy.
        assert!(!enabled(&rt, "fork-message-prompt"));
        click(&mut rt, "fork-message-prompt");
        assert_eq!(rt.state.forks.pending(), 1);
        http.quiet().await;
        // The receipt goes to launcher::choose_after, whose own test covers opening it.
        fork.reply(200, json!({"data":{"id":"new","fork":{"sessionID":"session","boundary":{"type":"before","messageID":"answer"}}}})).await;
        received(&mut rt, "fork receipt", |s| s.forks.pending() == 0).await;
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

/// The window scrolling up leaves: installed, but short of the end of the conversation.
#[test]
fn a_window_short_of_the_end_forks_and_edits() {
    platform::block_on(async {
        let http = Http::new().await;
        let detached = || {
            let mut s = state(&http.backend);
            let (mut reader, lane) = crate::chat::reader::Reader::open();
            reader.install(true);
            s.reader = Some(reader);
            s.history_detached = true;
            (s, lane)
        };
        let (mut s, _lane) = detached();
        assert_eq!(writes(&s), [false, true, true]);
        // Rows about to be replaced are not acted on.
        let reader = s.reader.as_mut().unwrap();
        reader.resume(crate::chat::reading::Bookmark::Latest);
        assert_eq!(writes(&s), [false, false, false]);

        let (s, _lane) = detached();
        let mut rt = runtime(s);
        activate_inline(&mut rt, "fork-message-prompt");
        sent_fork(&http, Some("answer"))
            .await
            .reply(409, json!({}))
            .await;
        received(&mut rt, "fork settled", |s| s.forks.pending() == 0).await;

        let (s, _lane) = detached();
        let mut rt = runtime(s);
        activate_inline(&mut rt, "revert-message-prompt");
        received(&mut rt, "edit dispatch", |s| {
            s.transcript_display.messages.pending()
        })
        .await;
        http.accept()
            .await
            .reply(200, json!({"data":{"messageID":"prompt"}}))
            .await;
        received(&mut rt, "prefilled draft", |s| {
            s.draft.text == "Original **prompt**"
        })
        .await;
        // The window is asked for again, from the end of what the undo leaves.
        assert!(rt.state.reader.as_ref().unwrap().is_resuming());
    });
}

/// The requests up to the fork itself: what follows the message, then the fork.
async fn sent_fork(http: &Http, next: Option<&str>) -> crate::files::test_http::Request {
    let lookup = http.accept().await;
    assert!(
        lookup
            .header
            .starts_with("POST /api/workspaces/owned/session-history/fork ")
    );
    assert_eq!(
        lookup.body,
        json!({"sessionID":"session","messageID":"prompt"})
    );
    lookup
        .reply(200, json!({"status":"found","next":next,"time":100}))
        .await;
    let fork = http.accept().await;
    assert!(
        fork.header
            .starts_with("POST /workspaces/owned/instance/api/session/session/fork ")
    );
    fork
}

fn copy_of_prompt(id: &str, created: u64) -> serde_json::Value {
    json!({"id":id,"time":{"created":created},"fork":{"sessionID":"session","boundary":{"type":"through","messageID":"prompt"}}})
}

#[test]
fn a_far_message_forks_without_reading_messages_however_long_the_copy_takes() {
    // Its own runtime: the clock can only be moved on a current-thread one.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let attempt = tokio::spawn(async move { backend.fork_after_message("prompt").await });
        let fork = sent_fork(&http, Some("answer")).await;
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(40)).await;
        tokio::time::resume();
        // A client that gave up would now be asking the server what became of the fork.
        http.quiet().await;
        fork.reply(200, json!({"data":{"id":"new","fork":{"sessionID":"session","boundary":{"type":"before","messageID":"answer"}}}})).await;
        assert_eq!(attempt.await.unwrap().unwrap(), "new");
    });
}

#[test]
fn a_lost_answer_is_settled_by_the_copy_it_made() {
    platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let attempt = tokio::spawn(async move { backend.fork_after_message("prompt").await });
        let lookup = http.accept().await;
        lookup
            .reply(200, json!({"status":"found","next":null,"time":100}))
            .await;
        // The connection closes with no answer while OpenCode goes on copying.
        drop(http.accept().await);
        // A copy made before this click, touched since, is not this one.
        for (forking, listed) in [
            (true, vec![copy_of_prompt("older", 99)]),
            (
                false,
                vec![copy_of_prompt("older", 99), copy_of_prompt("copy", 100)],
            ),
        ] {
            let ask = http.accept().await;
            assert_eq!(ask.body, json!({"sessionID":"session"}));
            ask.reply(200, json!({"forking":forking})).await;
            http.accept().await.reply(200, json!({"data":listed})).await;
        }
        assert_eq!(attempt.await.unwrap().unwrap(), "copy");
        http.quiet().await;

        // A server that gives no time cannot tell its copy from another: nothing is adopted.
        let backend = http.backend.clone();
        let attempt = tokio::spawn(async move { backend.fork_after_message("prompt").await });
        let lookup = http.accept().await;
        lookup
            .reply(200, json!({"status":"found","next":null}))
            .await;
        drop(http.accept().await);
        assert_eq!(
            attempt.await.unwrap().unwrap_err().to_string(),
            "fork failed"
        );
        http.quiet().await;
    });
}

#[test]
fn a_fork_goes_on_in_another_conversation_and_tells_its_failure_there() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut rt = runtime(state(&http.backend));
        activate_inline(&mut rt, "fork-message-prompt");
        let fork = sent_fork(&http, Some("answer")).await;
        let mut elsewhere = http.backend.clone();
        elsewhere.session = "elsewhere".into();
        rt.update(|s, _| {
            s.transcript_display.messages = Default::default();
            s.transcript_display.messages.backend = Some(elsewhere);
            s.input_scope = Default::default();
        });
        assert_eq!(rt.state.forks.pending(), 1);
        fork.reply(409, json!({})).await;
        received(&mut rt, "fork failure", |s| {
            s.forks.pending() == 0
                && s.transcript_display
                    .messages
                    .error_dialog_open(&s.input_scope)
        })
        .await;
    });
}

#[test]
fn fork_uses_the_native_successor_and_prune_sends_only_confirmed_indexes() {
    platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let exercise = tokio::spawn(async move {
            let fork = backend.fork_after_message("prompt").await.unwrap();
            assert_eq!(fork, "new");
            let preview = backend.preview_message_prune("answer").await.unwrap();
            assert_eq!(preview.counts(), (1, 1));
            backend.prune_message(preview).await.unwrap();
        });
        let respond = async {
            // A server that cannot read the database: the messages are read.
            let lookup = http.accept().await;
            lookup.reply(200, json!({"status":"unavailable"})).await;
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
        let attempt = tokio::spawn(async move { backend.fork_after_message("prompt").await });
        // An older server has no such route.
        http.accept().await.reply(501, json!({})).await;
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
