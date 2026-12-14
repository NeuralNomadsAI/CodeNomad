use super::*;
use crate::{
    Message, Phase,
    composer::draft::Attachment,
    transport::{Command, PromptOutcome},
    workspace,
};
use rune::{Env, Runtime, edit::TextEdit};

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn keep_as_draft_checks_once_per_click_and_releases_only_exact_idle_absence() {
    use crate::files::test_http::{Http, wait};
    use serde_json::json;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.composer.picker.bind(http.backend.clone());
        s.draft = TextEdit::new("keep this");
        let mut rt = Runtime::new(s, crate::view, (800.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt");
        };
        let id = prompt.id.unwrap();
        assert!(!recover_draft::enabled(&rt.state, &id));
        acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
        assert!(!can_send(&rt.state));
        http.quiet().await;

        let missing = json!({
            "_tag": "MessageNotFoundError",
            "sessionID": http.backend.session,
            "messageID": id
        });
        for (index, (status, message, activity, expected)) in [
            (
                404,
                missing.clone(),
                Some(json!({"busy": 3, "idle": 2})),
                Some("promptInput.send.keepDraftRunning"),
            ),
            (
                200,
                json!({"data": {"type": "user", "id": id}}),
                None,
                Some("promptInput.send.keepDraftFound"),
            ),
            (
                404,
                json!({"_tag": "MessageNotFoundError", "sessionID": "session", "messageID": "other"}),
                None,
                Some("promptInput.send.keepDraftFailed"),
            ),
            (404, missing, Some(json!({"busy": 3, "idle": 4})), None),
        ].into_iter().enumerate() {
            rt.frame(0.02);
            let (x, y) = rt.find("composer-keep-unconfirmed-draft").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            rt.frame(0.02);
            assert_eq!(
                recover_draft::status(&rt.state, &id),
                Some("promptInput.send.keepDraftChecking"),
                "click {index} did not start the request"
            );
            let request = http.accept().await;
            assert!(
                request.header.starts_with(&format!(
                    "GET /workspaces/owned/instance/api/session/session/message/{id} "
                )),
                "{}",
                request.header
            );
            request.reply(status, message).await;
            if let Some(time) = activity {
                let request = http.accept().await;
                assert!(
                    request
                        .header
                        .starts_with("GET /workspaces/owned/instance/api/session/session "),
                    "{}",
                    request.header
                );
                request
                    .reply(200, json!({"data": {"id": "session", "time": time}}))
                    .await;
            }
            wait(async {
                loop {
                    let mut done = false;
                    rt.update(|s, tx| done = recover_draft::poll(s, tx));
                    if done {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await;
            assert_eq!(recover_draft::status(&rt.state, &id), expected);
            assert_eq!(
                rt.state.composer.unconfirmed_id().is_some(),
                expected.is_some()
            );
            assert_eq!(rt.state.draft.text, "keep this");
            assert!(receiver.try_recv().is_err());
            http.quiet().await;
        }
        assert!(can_send(&rt.state));
        assert!(matches!(rt.state.phase, Phase::Ready));
        assert!(rt.state.messages.iter().all(|row| row.id != id));
        assert!(!rt.state.composer.send_error);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn admission_idle_draft_check_survives_an_unrelated_preferences_event() {
    use crate::files::test_http::{Http, wait};
    use crate::transport::Event;
    use serde_json::json;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (sender, receiver) = codenomad_client::bounded(1);
        let (events, incoming) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.incoming = Some(incoming);
        s.composer.picker.bind(http.backend.clone());
        s.draft = TextEdit::new("keep this");
        let mut tx = rune::Tx::default();
        send(&mut s, &mut tx, false);
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt");
        };
        let id = prompt.id.unwrap();
        acknowledge(&mut s, &id, PromptOutcome::Unconfirmed);
        recover_draft::start(&mut s, &id, &mut tx);
        let lookup = http.accept().await;
        events
            .try_send(Event::Preferences(
                codenomad_client::settings::Owner::Config,
            ))
            .unwrap();
        crate::chat::events::poll_chat(&mut s, 8);
        lookup
            .reply(
                404,
                json!({
                    "_tag":"MessageNotFoundError", "sessionID":"session", "messageID":id
                }),
            )
            .await;
        http.accept()
            .await
            .reply(
                200,
                json!({"data":{"id":"session","time":{"busy":3,"idle":4}}}),
            )
            .await;
        wait(async {
            while !recover_draft::poll(&mut s, &mut tx) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(s.composer.unconfirmed_id().is_none());
        assert_eq!(s.draft.text, "keep this");
        assert!(matches!(s.phase, Phase::Ready));
    });
}

#[test]
fn missing_receipt_cannot_replay_and_only_original_native_id_releases_it() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.draft = TextEdit::new("attempt");
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    let id = prompt.id.unwrap();
    let row = rt.state.messages[0].clone();
    acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
    assert_eq!(rt.state.draft.text, "attempt");
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    // Retaining the local optimistic row must NOT self-confirm the unconfirmed attempt.
    reconcile(&mut rt.state);
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    rt.state.draft = TextEdit::new("new draft");
    rt.state.messages.push(
        Message {
            id: "other".into(),
            ..row.as_ref().clone()
        }
        .into(),
    );
    reconcile(&mut rt.state);
    rt.update(|s, tx| send(s, tx, false));
    assert!(receiver.try_recv().is_err());
    // Installing an authoritative native page clears optimistic_id and releases the lock.
    crate::chat::reader::install_page(
        &mut rt.state,
        crate::history::Page {
            rows: vec![row],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
        None,
    );
    assert!(rt.state.composer.unconfirmed.is_none());
    assert!(!rt.state.composer.announce_unconfirmed);
    assert_eq!(rt.state.draft.text, "new draft");
}

#[test]
fn scroll_rollback_after_trimmed_sync_never_confirms_unconfirmed_optimistic_prompt() {
    let (sender, receiver) = codenomad_client::bounded(2);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.messages = (0..4)
        .map(|i| {
            Message {
                id: format!("auth-{i}"),
                role: "assistant".into(),
                body: format!("history {i}"),
                completed: true,
                usage: None,
                parts: vec![],
            }
            .into()
        })
        .collect();
    s.draft = TextEdit::new("attempt");
    let (reader, lane) = crate::chat::reader::Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (640.0, 480.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    let id = prompt.id.unwrap();
    acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    assert_eq!(rt.state.composer.optimistic_id(), Some(id.as_str()));
    assert_eq!(rt.state.draft.text, "attempt");

    // Suspend + resume so ReaderSync enters the resuming path, then deliver a trimmed
    // authoritative page that omits both older history and the unconfirmed optimistic prompt.
    rt.update(|s, tx| {
        crate::chat::reader::suspend(s);
        crate::chat::reader::resume(s, tx);
    });
    let kept_rows: Vec<_> = rt.state.messages[2..4].to_vec();
    let generation = rt.state.reader.as_ref().unwrap().generation();
    lane.events
        .try_send((
            generation,
            0,
            crate::transport::Event::ReaderSync {
                page: crate::history::Page {
                    rows: kept_rows,
                    older: Some("cursor-older".into()),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    assert!(crate::chat::events::poll_chat_for_window(&mut rt.state, 64, false, 0.0).changed);
    assert_eq!(rt.state.composer.optimistic_id(), None);
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));

    // A manual scroll rollback must restore only authoritative rows and keep the prompt locked.
    rt.update(|s, tx| {
        assert!(crate::chat::reader::undo_sync_for_manual_scroll(s, 0, tx));
    });
    assert!(!rt.state.messages.iter().any(|row| row.id == id));
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    assert_eq!(rt.state.draft.text, "attempt");
    assert!(!can_send(&rt.state));
}

#[test]
fn scroll_rollback_preserves_online_phase_and_reader_send_barrier() {
    let (sender, _receiver) = codenomad_client::bounded(2);
    let (out, incoming) = codenomad_client::bounded(8);
    let mut s = crate::init();
    s.phase = Phase::StreamDisconnected { running: false };
    s.stream_offline = true;
    s.commands = Some(sender);
    s.incoming = Some(incoming);
    s.messages = (0..4)
        .map(|i| {
            Message {
                id: format!("row-{i}"),
                role: "assistant".into(),
                body: format!("message {i}"),
                completed: true,
                usage: None,
                parts: vec![],
            }
            .into()
        })
        .collect();
    s.draft = TextEdit::new("send after reconnect");
    let (reader, lane) = crate::chat::reader::Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (640.0, 480.0), Env::new(false, 1.0));

    rt.update(|s, tx| {
        crate::chat::reader::suspend(s);
        crate::chat::reader::resume(s, tx);
    });
    let trimmed: Vec<_> = rt.state.messages[2..4].to_vec();
    let generation = rt.state.reader.as_ref().unwrap().generation();
    lane.events
        .try_send((
            generation,
            0,
            crate::transport::Event::ReaderSync {
                page: crate::history::Page {
                    rows: trimmed.clone(),
                    older: Some("cursor-older".into()),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    assert!(crate::chat::events::poll_chat_for_window(&mut rt.state, 64, false, 0.0).changed);
    assert!(rt.state.phase == Phase::Ready);
    assert!(!rt.state.stream_offline);

    // Rolling back the trimmed sync re-arms resume_pending, so sending must remain blocked
    // rather than reviving Phase::StreamDisconnected to bypass the online reader barrier.
    rt.update(|s, tx| {
        assert!(crate::chat::reader::undo_sync_for_manual_scroll(s, 0, tx));
    });
    assert!(rt.state.phase == Phase::Ready);
    assert!(!rt.state.stream_offline);
    assert!(!can_send(&rt.state));

    // Dropping SSE after rollback enters StreamDisconnected (offline send exception applies
    // because the reader is already installed), then AgentHint(true) announces reconnect and
    // must end the offline exception before the replacement ReaderSync clears resume_pending.
    out.try_send(crate::transport::Event::ConnectionLost)
        .unwrap();
    assert!(crate::chat::events::poll_chat_for_window(&mut rt.state, 64, false, 0.0).changed);
    assert!(matches!(
        rt.state.phase,
        Phase::StreamDisconnected { running: false }
    ));
    assert!(rt.state.stream_offline);
    assert!(can_send(&rt.state));

    // A host SSE preferences invalidation or host SSE reopen before upstream status arrives
    // must not revoke the reader's offline send exception while upstream is still down.
    out.try_send(crate::transport::Event::Preferences(
        codenomad_client::settings::Owner::Config,
    ))
    .unwrap();
    assert!(crate::chat::events::poll_chat_for_window(&mut rt.state, 64, false, 0.0).changed);
    assert!(rt.state.conversation_stream_connected);
    assert!(can_send(&rt.state));

    out.try_send(crate::transport::Event::AgentHint(true))
        .unwrap();
    assert!(crate::chat::events::poll_chat_for_window(&mut rt.state, 64, false, 0.0).changed);
    assert!(rt.state.stream_offline);
    assert!(rt.state.conversation_stream_connected);
    assert!(rt.state.reader.as_ref().unwrap().is_resuming());
    assert!(can_send(&rt.state));
    // Even if agent status HTTP read promotes phase to Ready while upstream SSE is still
    // down, the armed reader offline_send exception keeps Send eligible (paging stays gated).
    rt.state.phase = Phase::Ready;
    rt.state.can_older = true;
    assert!(can_send(&rt.state));
    assert!(!crate::chat::reader::older(&mut rt.state));

    // Once upstream reports ready, end the offline send exception while keeping
    // resume_pending armed until the replacement ReaderSync installs.
    out.try_send(crate::transport::Event::UpstreamReady)
        .unwrap();
    assert!(crate::chat::events::poll_chat_for_window(&mut rt.state, 64, false, 0.0).changed);
    assert!(rt.state.stream_offline);
    assert!(rt.state.reader.as_ref().unwrap().is_resuming());
    assert!(rt.state.reader.as_ref().unwrap().blocks_send());
    assert!(!can_send(&rt.state));
    assert!(!crate::chat::reader::older(&mut rt.state));

    let generation = rt.state.reader.as_ref().unwrap().generation();
    lane.events
        .try_send((
            generation,
            0,
            crate::transport::Event::ReaderSync {
                page: crate::history::Page {
                    rows: trimmed,
                    older: Some("cursor-older".into()),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 2,
            },
        ))
        .unwrap();
    assert!(crate::chat::events::poll_chat_for_window(&mut rt.state, 64, false, 0.0).changed);
    assert!(rt.state.phase == Phase::Ready);
    assert!(!rt.state.stream_offline);
    assert!(!rt.state.reader.as_ref().unwrap().is_resuming());
    assert!(can_send(&rt.state));
}

#[test]
fn direct_mode_keeps_send_eligible_across_reconnect_hint_before_sync() {
    let (sender, _receiver) = codenomad_client::bounded(2);
    let (out, incoming) = codenomad_client::bounded(4);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.commands = Some(sender);
    s.incoming = Some(incoming);
    s.draft = TextEdit::new("direct send across hint");
    assert!(s.reader.is_none());

    out.try_send(crate::transport::Event::ConnectionLost)
        .unwrap();
    assert!(crate::chat::events::poll_chat(&mut s, 16));
    assert!(matches!(
        s.phase,
        Phase::StreamDisconnected { running: false }
    ));
    assert!(s.stream_offline);
    assert!(!s.conversation_stream_connected);
    assert!(can_send(&s));

    out.try_send(crate::transport::Event::AgentHint(true))
        .unwrap();
    assert!(crate::chat::events::poll_chat(&mut s, 16));
    assert!(matches!(
        s.phase,
        Phase::StreamDisconnected { running: false }
    ));
    assert!(s.stream_offline);
    assert!(s.conversation_stream_connected);
    assert!(can_send(&s));
}

#[test]
fn unconfirmed_lock_persists_across_session_reopen_and_announces_uncertainty() {
    let (sender, receiver) = codenomad_client::bounded(2);
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut first = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    first.workspace = "ws".into();
    first.session = "ses-1".into();
    let mut second = first.clone();
    second.session = "ses-2".into();
    let project = crate::catalog::Project {
        id: "ws".into(),
        path: "/tmp/ws".into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    workspace::opened(&mut s, &project);
    workspace::bound(&mut s, &first);
    s.phase = Phase::Ready;
    s.commands = Some(sender.clone());
    s.composer.picker.set_attachments_supported(true);
    s.composer.draft.attachments.push(Attachment::Device {
        name: "clip.png".into(),
        mime: "image/png".into(),
        bytes: std::sync::Arc::from(vec![7u8; 4096]),
        token: None,
    });
    s.draft = TextEdit::new("attempt");
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    let id = prompt.id.unwrap();
    let row = rt.state.messages.pop().unwrap();
    acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
    assert!(rt.state.composer.announce_unconfirmed);
    assert!(rt.state.composer.restored);
    let mut seen = std::collections::HashSet::new();
    assert_eq!(
        rt.state.composer.add_unique_inline_usage(&mut seen, true),
        (1, 4096),
        "restored shared Arc attachment bytes must be counted once across draft and unconfirmed lock"
    );
    // Adding a second distinct device attachment counts both unique Arc allocations once.
    let mut with_extra = rt.state.composer.draft.clone();
    with_extra.attachments.push(Attachment::Device {
        name: "extra.png".into(),
        mime: "image/png".into(),
        bytes: std::sync::Arc::from(vec![9u8; 2048]),
        token: None,
    });
    let saved_draft = std::mem::replace(&mut rt.state.composer.draft, with_extra);
    let mut seen_with_extra = std::collections::HashSet::new();
    assert_eq!(
        rt.state
            .composer
            .add_unique_inline_usage(&mut seen_with_extra, true),
        (2, 4096 + 2048),
        "adding a new file to a restored draft must not double-count restored Arc bytes"
    );
    rt.state.composer.draft = saved_draft;
    workspace::capture(&mut rt.state);
    workspace::bound(&mut rt.state, &second);
    assert!(rt.state.composer.unconfirmed_id().is_none());
    let restored_draft = workspace::bound(&mut rt.state, &first);
    rt.state.draft = TextEdit::new(restored_draft);
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    assert!(!can_send(&rt.state));
    // Reopening retains the unconfirmed lock and the saved native draft attachments.
    let tab_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| workspace::close(s, &tab_key, tx));
    assert_ne!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        tab_key.as_str(),
        "closing the active tab must replace it with a fresh tab"
    );
    workspace::opened(&mut rt.state, &project);
    let reopened_draft = workspace::bound(&mut rt.state, &first);
    rt.state.draft = TextEdit::new(reopened_draft);
    rt.state.composer.attachments_missing = false;
    rt.state.phase = Phase::Ready;
    rt.state.commands = Some(sender.clone());
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    let mut reopened_seen = std::collections::HashSet::new();
    assert_eq!(
        rt.state
            .composer
            .add_unique_inline_usage(&mut reopened_seen, true),
        if cfg!(target_arch = "wasm32") {
            (0, 0)
        } else {
            (1, 4096)
        },
    );
    assert!(
        !rt.state.composer.attachments_missing,
        "reopen assertion must isolate the unconfirmed lock rather than missing attachments"
    );
    assert!(
        !can_send(&rt.state),
        "reopened session must remain blocked by the unconfirmed lock even with live commands"
    );
    // Anchor installation reconciles the unconfirmed send just like Sync and pagination.
    crate::chat::reader::install_anchor(
        &mut rt.state,
        crate::history::Page {
            rows: vec![row],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
    );
    assert!(rt.state.composer.unconfirmed_id().is_none());
    assert!(
        rt.state.draft.text.is_empty(),
        "confirming a reopened unconfirmed attempt must clear its untouched restored draft"
    );
    workspace::bound(&mut rt.state, &second);
    let after_confirm = workspace::bound(&mut rt.state, &first);
    assert!(
        after_confirm.is_empty(),
        "confirmed draft must not resurrect after switching sessions"
    );
    assert!(rt.state.composer.unconfirmed_id().is_none());
}

#[test]
fn unconfirmed_lock_blocks_sibling_tab_and_clears_globally_on_reconcile() {
    let (sender, receiver) = codenomad_client::bounded(2);
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut first = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    first.workspace = "ws".into();
    first.session = "ses-1".into();
    let project = crate::catalog::Project {
        id: "ws".into(),
        path: "/tmp/ws".into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    workspace::opened(&mut s, &project);
    workspace::bound(&mut s, &first);
    s.phase = Phase::Ready;
    s.commands = Some(sender.clone());
    s.draft = TextEdit::new("tab A attempt");
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    let tab_a = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    // Open sibling Tab B on the exact same project and session.
    rt.update(|s, tx| workspace::new_tab(s, tx));
    let tab_b = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    workspace::opened(&mut rt.state, &project);
    workspace::bound(&mut rt.state, &first);
    rt.state.phase = Phase::Ready;
    rt.state.commands = Some(sender.clone());
    rt.state.draft = TextEdit::new("tab B draft");
    // Switch back to Tab A and send -> Unconfirmed.
    rt.update(|s, tx| workspace::select(s, &tab_a, tx));
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    let id = prompt.id.unwrap();
    // Keep the optimistic row in Tab A: Unconfirmed must NOT self-confirm on its own local echo.
    let native_row = rt
        .state
        .messages
        .iter()
        .find(|row| row.id == id)
        .unwrap()
        .clone();
    acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    assert_eq!(rt.state.draft.text, "tab A attempt");
    assert!(rt.state.composer.announce_unconfirmed);
    assert!(!can_send(&rt.state));
    // Origin Tab A browses Recall while holding the restored unconfirmed draft and an error flag.
    rt.state.composer.send_error = true;
    rt.update(|s, tx| {
        assert!(crate::composer::recall::step(s, true, true, tx));
    });
    assert!(rt.state.composer.recall.is_some());
    // Switching to already-open sibling Tab B must block sending while Tab A is still open.
    rt.update(|s, tx| workspace::select(s, &tab_b, tx));
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    assert!(!can_send(&rt.state));
    // Native sync in sibling Tab B reconciles globally, clearing Tab A's Recall saved draft and error flags.
    crate::chat::reader::install_page(
        &mut rt.state,
        crate::history::Page {
            rows: vec![native_row],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
        None,
    );
    assert!(rt.state.composer.unconfirmed_id().is_none());
    assert!(!rt.state.composer.announce_unconfirmed);
    assert_eq!(rt.state.draft.text, "tab B draft");
    // Returning to Tab A must show cleared lock, cleared errors, and cleared Recall saved draft.
    rt.update(|s, tx| workspace::select(s, &tab_a, tx));
    assert!(rt.state.composer.unconfirmed_id().is_none());
    assert!(!rt.state.composer.send_error);
    assert!(!rt.state.composer.announce_unconfirmed);
    crate::composer::recall::restore(&mut rt.state);
    assert!(rt.state.draft.text.is_empty());
    // Closing sibling Tab B afterwards must not reintroduce the reconciled lock.
    rt.update(|s, tx| workspace::close(s, &tab_b, tx));
    assert!(rt.state.composer.unconfirmed_id().is_none());
    assert!(!workspace::has_unconfirmed(&rt.state));
    rt.state.draft = TextEdit::new("next");
    assert!(can_send(&rt.state));
}

#[test]
fn direct_mode_enforces_window_device_attachment_budget_with_prompt_history() {
    let mut s = crate::init();
    assert!(s.workspace.is_none());
    // Record 60 MiB of distinct inline device files in direct-mode prompt_history.
    for index in 0..12 {
        s.draft = TextEdit::new(format!("history-{index}"));
        s.composer.draft.attachments.clear();
        s.composer.draft.attachments.push(Attachment::Device {
            name: format!("h-{index}.bin"),
            mime: "application/octet-stream".into(),
            bytes: std::sync::Arc::from(vec![index as u8; 5 * 1024 * 1024]),
            token: None,
        });
        assert!(crate::composer::recall::record(
            &mut s,
            format!("history-{index}"),
            false
        ));
    }
    s.draft.clear();
    s.composer.draft.attachments.clear();
    // Adding a new 5 MiB distinct device file pushes total to 65 MiB (> 64 MiB budget).
    s.composer.draft.attachments.push(Attachment::Device {
        name: "over-limit.bin".into(),
        mime: "application/octet-stream".into(),
        bytes: std::sync::Arc::from(vec![99u8; 5 * 1024 * 1024]),
        token: None,
    });
    assert!(
        !workspace::attachment_draft_admissible(&s),
        "direct mode must enforce the 64 MiB window device attachment budget including prompt_history"
    );
}

#[test]
fn recall_zero_byte_files_count_toward_window_device_file_limit() {
    let mut s = crate::init();
    assert!(s.workspace.is_none());
    let files_per_entry = 8usize;
    let entries = workspace::MAX_WINDOW_DEVICE_FILES / files_per_entry;
    assert_eq!(
        entries * files_per_entry,
        workspace::MAX_WINDOW_DEVICE_FILES
    );
    for index in 0..entries {
        s.draft = TextEdit::new(format!("zero-{index}"));
        s.composer.draft.attachments.clear();
        for file in 0..files_per_entry {
            s.composer.draft.attachments.push(Attachment::Device {
                name: format!("empty-{index}-{file}.txt"),
                mime: "text/plain".into(),
                bytes: std::sync::Arc::from(Vec::<u8>::new()),
                token: None,
            });
        }
        assert!(crate::composer::recall::record(
            &mut s,
            format!("zero-{index}"),
            false
        ));
    }
    s.draft.clear();
    s.composer.draft.attachments.clear();
    s.composer.draft.attachments.push(Attachment::Device {
        name: "over-file-limit.txt".into(),
        mime: "text/plain".into(),
        bytes: std::sync::Arc::from(Vec::<u8>::new()),
        token: None,
    });
    assert!(
        !workspace::attachment_draft_admissible(&s),
        "distinct zero-byte files in Recall must count toward MAX_WINDOW_DEVICE_FILES"
    );
}

#[test]
fn oldest_is_blocked_while_stream_is_offline_in_detached_history() {
    let (sender, receiver) = codenomad_client::bounded(1);
    let mut s = crate::init();
    s.phase = Phase::Ready;
    s.history_detached = true;
    s.stream_offline = true;
    s.can_older = true;
    s.commands = Some(sender);
    s.messages.push(
        Message {
            completed: true,
            id: "m1".into(),
            role: "user".into(),
            body: "hello".into(),
            usage: None,
            parts: vec![],
        }
        .into(),
    );
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        crate::chat::reader::oldest(s, tx);
    });
    assert!(receiver.try_recv().is_err());
}

#[test]
fn closed_tab_reconcile_matches_attachments_and_forgets_recall_bytes() {
    let (sender, receiver) = codenomad_client::bounded(2);
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut first = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    first.workspace = "ws".into();
    first.session = "ses-1".into();
    let project = crate::catalog::Project {
        id: "ws".into(),
        path: "/tmp/ws".into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    workspace::opened(&mut s, &project);
    workspace::bound(&mut s, &first);
    s.phase = Phase::Ready;
    s.commands = Some(sender.clone());
    s.composer.picker.set_attachments_supported(true);
    // Send an attachment-only prompt (empty text + skill + device file) -> Unconfirmed.
    s.composer.draft.attachments.push(Attachment::Skill {
        id: "review".into(),
        name: "Review".into(),
    });
    s.composer.draft.attachments.push(Attachment::Device {
        name: "big.bin".into(),
        mime: "application/octet-stream".into(),
        bytes: std::sync::Arc::from(vec![3u8; 4 * 1024 * 1024]),
        token: None,
    });
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    let id = prompt.id.unwrap();
    let row = rt.state.messages.pop().unwrap();
    acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    // Closing the tab must release Recall's 4 MiB device bytes for that tab.
    let tab_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| workspace::close(s, &tab_key, tx));
    let mut seen = std::collections::HashSet::new();
    assert_eq!(
        rt.state.prompt_history.unique_inline_usage(&mut seen),
        (0, 0),
        "closing a tab must drop Recall inline bytes belonging to that tab"
    );
    // Reopen the project and session: attachment-only draft is restored (with Skill kept),
    // and confirming the native message clears the restored Skill attachment too.
    workspace::opened(&mut rt.state, &project);
    let reopened_text = workspace::bound(&mut rt.state, &first);
    rt.state.draft = TextEdit::new(reopened_text);
    assert!(rt.state.draft.text.is_empty());
    assert_eq!(
        rt.state.composer.draft.attachments.len(),
        if cfg!(target_arch = "wasm32") { 1 } else { 2 }
    );
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    crate::chat::reader::install_page(
        &mut rt.state,
        crate::history::Page {
            rows: vec![row],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
        None,
    );
    assert!(rt.state.composer.unconfirmed_id().is_none());
    assert!(
        rt.state.composer.draft.attachments.is_empty(),
        "confirming an attachment-only unconfirmed send must clear its restored attachments"
    );
    assert!(!rt.state.composer.attachments_missing);
}

#[test]
fn closed_tab_reconcile_preserves_independent_draft_with_different_attachments() {
    let (sender, receiver) = codenomad_client::bounded(2);
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let mut first = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    first.workspace = "ws".into();
    first.session = "ses-1".into();
    let project = crate::catalog::Project {
        id: "ws".into(),
        path: "/tmp/ws".into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    workspace::opened(&mut s, &project);
    workspace::bound(&mut s, &first);
    s.phase = Phase::Ready;
    s.commands = Some(sender.clone());
    s.composer.picker.set_attachments_supported(true);
    // Tab A has text "same" + Skill("alpha"), closes and enters ui.closed.
    s.draft = TextEdit::new("same");
    s.composer.draft.attachments.push(Attachment::Skill {
        id: "alpha".into(),
        name: "Alpha".into(),
    });
    let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
    let tab_a = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| workspace::new_tab(s, tx));
    workspace::opened(&mut rt.state, &project);
    workspace::bound(&mut rt.state, &first);
    rt.state.phase = Phase::Ready;
    rt.state.commands = Some(sender.clone());
    rt.state.composer.picker.set_attachments_supported(true);
    // Close Tab A so its draft ("same" + Skill("alpha")) sits in ui.closed.
    rt.update(|s, tx| workspace::close(s, &tab_a, tx));
    // Tab B sends text "same" with NO attachments -> Unconfirmed, then confirmed.
    rt.state.draft = TextEdit::new("same");
    rt.update(|s, tx| send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt")
    };
    let id = prompt.id.unwrap();
    let row = rt.state.messages.pop().unwrap();
    acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
    crate::chat::reader::install_page(
        &mut rt.state,
        crate::history::Page {
            rows: vec![row],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
        None,
    );
    assert!(rt.state.composer.unconfirmed_id().is_none());
    // Reopening a fresh tab must still see Tab A's distinct draft ("same" + Skill("alpha")) intact.
    rt.update(|s, tx| workspace::new_tab(s, tx));
    workspace::opened(&mut rt.state, &project);
    let text = workspace::bound(&mut rt.state, &first);
    assert_eq!(text, "same");
    assert_eq!(rt.state.composer.draft.attachments.len(), 1);
}
