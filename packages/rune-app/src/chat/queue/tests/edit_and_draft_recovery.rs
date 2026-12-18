use super::*;
use crate::{Phase, files::test_http::Http};
use codenomad_client::transport::Event;

#[test]
fn edit_preserves_prompt_in_recovery_slot_when_draft_changes_or_tab_suspends() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.messages = vec![user_row("u1", "First")];
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![
                queued("q1", Delivery::Queue, "Preserve me"),
                queued("q2", Delivery::Queue, "Second queued"),
            ],
        );
        let mut rt = runtime(s);

        click(&mut rt, "queued-edit-q1");
        wait_queue(&mut rt, "edit delete dispatch", |s| {
            s.transcript_display.queue.pending()
        })
        .await;
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("DELETE /workspaces/owned/instance/api/session/session/inbox/q1 ")
        );

        // Tab suspends while DELETE is in flight even with an EMPTY draft -> must land in recovery slot.
        rt.update(|s, _| {
            s.renew_scope();
            s.transcript_display.queue.suspend();
        });
        req.reply(204, json!(null)).await;
        wait_queue(&mut rt, "suspended edit settled into recovery slot", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;
        assert_eq!(
            rt.state.draft.text, "",
            "suspended edit must not silently hijack an empty draft"
        );
        assert_eq!(
            rt.state.transcript_display.queue.saved_edit(),
            Some("Preserve me"),
            "suspended edit must be preserved in recovery slot"
        );

        // Even once authoritative inbox re-enables actions and draft is empty, a second Edit is blocked while saved_edit is populated.
        let (ev_tx, ev_rx) = bounded(4);
        rt.update(|s, _| s.incoming = Some(ev_rx));
        let rev = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1));
        ev_tx
            .try_send(Event::Inbox {
                items: vec![queued("q2", Delivery::Queue, "Second queued")],
                authoritative: true,
                fence: Some(
                    codenomad_client::inbox::InboxFence::from_revision(rev, 1).with_sync_epoch(1),
                ),
            })
            .unwrap();
        rt.update(|s, _| {
            assert!(crate::chat::events::poll_chat(s, 4));
        });
        settle(&mut rt);
        click(&mut rt, "queued-edit-q2");
        http.quiet().await;
        assert!(
            !rt.state.transcript_display.queue.pending(),
            "second Edit must be disabled while recovery slot holds a saved prompt"
        );

        // Restore works even when draft has text, moving the saved prompt into the composer.
        rt.update(|s, _| s.draft.replace_text("new draft"));
        settle(&mut rt);
        assert!(rt.find("queued-edit-recovery").is_some());
        assert!(rt.find("queued-edit-preview").is_some());
        assert!(rt.find("queued-edit-copy").is_some());
        assert!(rt.find("queued-edit-discard").is_some());
        click(&mut rt, "queued-edit-restore");
        assert_eq!(rt.state.draft.text, "Preserve me");
        assert_eq!(rt.state.transcript_display.queue.saved_edit(), None);

        // Text typed while the DELETE is in flight stays; the prompt waits in the recovery slot.
        settle(&mut rt);
        click(&mut rt, "queued-edit-q2");
        wait_queue(&mut rt, "second edit dispatch", |s| {
            s.transcript_display.queue.pending()
        })
        .await;
        let req = http.accept().await;
        assert!(req.header.starts_with("DELETE "));
        rt.update(|s, _| s.draft.replace_text("typed meanwhile"));
        req.reply(204, json!(null)).await;
        wait_queue(&mut rt, "edit settled after typing", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;
        assert_eq!(rt.state.draft.text, "typed meanwhile");
        assert_eq!(
            rt.state.transcript_display.queue.saved_edit(),
            Some("Second queued")
        );
    });
}

#[test]
fn restore_draft_clears_stale_recall_cursor_and_slash_notice() {
    let mut s = crate::init();
    s.composer.builtin_slash.notice = Some("old slash error".into());
    let mut rt = runtime(s);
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
        restore_draft(s, "Edited queued prompt", tx);
    });
    assert_eq!(rt.state.draft.text, "Edited queued prompt");
    assert!(
        rt.state.composer.recall.is_none(),
        "restoring a queued edit into the composer must clear stale recall state"
    );
    assert!(rt.state.composer.builtin_slash.notice.is_none());
}

#[test]
fn audit_chat_queue_edit_preserves_shell_mode_entered_during_cancellation() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![queued("q1", Delivery::Queue, "Follow-up")],
        );
        let mut rt = runtime(s);
        click(&mut rt, "queued-edit-q1");
        let request = http.accept().await;
        rt.update(|s, tx| {
            s.draft.insert("!");
            assert!(crate::composer::view::enter_shell_from_edit(s, tx, true));
            assert!(s.draft.text.is_empty());
        });
        request.reply(204, json!(null)).await;
        wait_queue(&mut rt, "edit settled", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;
        assert!(rt.state.composer.shell_mode);
        assert_eq!(
            rt.state.transcript_display.queue.saved_edit(),
            Some("Follow-up")
        );
    });
}

#[test]
fn restore_draft_syncs_draft_was_empty_for_web_shell_mode_detection() {
    let mut rt = runtime(crate::init());

    // Restoring non-empty queued text over an empty draft must immediately mark
    // draft_was_empty=false so a subsequent edit to "!" before the next view render
    // does not spuriously enter shell mode.
    rt.update(|s, tx| {
        assert!(s.draft.text.is_empty());
        assert!(s.composer.draft_was_empty.get());
        restore_draft(s, "Queued prompt", tx);
        assert!(
            !s.composer.draft_was_empty.get(),
            "restoring non-empty queued text must clear draft_was_empty immediately"
        );
        s.draft.replace_text("!");
        assert!(
            !crate::composer::view::enter_shell_from_edit(s, tx, true),
            "replacing restored non-empty text with '!' before a render must not enter shell mode"
        );
        assert!(!s.composer.shell_mode);
        assert_eq!(s.draft.text, "!");
    });

    // Restoring empty text over a non-empty draft must immediately mark
    // draft_was_empty=true so typing "!" before the next view render still enters shell mode.
    rt.update(|s, tx| {
        s.draft.replace_text("Existing unsent draft");
        s.composer.draft_was_empty.set(false);
        restore_draft(s, "", tx);
        assert!(
            s.composer.draft_was_empty.get(),
            "restoring empty text must set draft_was_empty immediately"
        );
        s.draft.insert("!");
        assert!(
            crate::composer::view::enter_shell_from_edit(s, tx, true),
            "typing '!' immediately after restoring an empty draft must enter shell mode"
        );
        assert!(s.composer.shell_mode);
        assert!(s.draft.text.is_empty());
    });
}
