use super::super::*;

#[test]
fn a_press_held_on_send_is_cancelled_when_the_pending_selection_binds() {
    let mut s = init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = Ui::new();
    ui.ready = true;
    let mut saved = workspace("old-session", "Old draft");
    saved
        .drafts
        .insert("new-session".into(), "New draft".into());
    ui.entries[0].saved = Tab::Workspace(saved);
    ui.entries[0].binding = Some(backend("old-session"));
    let (old_commands, old) = bounded(1);
    s.commands = Some(old_commands);
    s.draft = TextEdit::new("Old draft");
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    for _ in 0..8 {
        rt.frame(0.02);
    }
    let (x, y) = rt.find("send").unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.02);
    let (new_commands, new) = bounded(1);
    rt.update(move |s, tx| {
        s.draft = TextEdit::new(bound(s, &backend("new-session")));
        s.commands = Some(new_commands);
        s.renew_scope();
        tx.instant();
    });
    rt.frame(0.02);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(old.try_recv().is_err() && new.try_recv().is_err());
    assert_eq!(rt.state.draft.text, "New draft");
}

#[test]
fn retry_rebinds_when_the_event_lane_is_gone_even_if_the_command_relay_is_open() {
    let mut s = init();
    crate::gallery::shell::fixture(&mut s);
    let backend = backend("session");
    let launcher = s.screen.launcher_mut().unwrap();
    launcher.connection = Some(backend.clone());
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(workspace("session", "keep this draft"));
    ui.entries[0].binding = Some(backend);
    s.workspace = Some(ui);
    s.draft = TextEdit::new("keep this draft");
    s.phase = Phase::Failed;
    let (events, incoming) = bounded(1);
    drop(events);
    s.incoming = Some(incoming);
    let (out, relay) = bounded(1);
    s.commands = Some(out);
    let mut rt = runtime(s);
    rt.update(crate::retry_connection);
    assert!(
        rt.state.screen.launcher().unwrap().pending,
        "retry starts a targeted read"
    );
    assert!(relay.try_recv().is_err());
    assert_eq!(rt.state.draft.text, "keep this draft");
}

#[test]
fn confirmed_missing_selection_does_not_block_future_project_restoration() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(workspace("missing", "saved draft"));
    ui.entries[0].binding = Some(backend("missing"));
    s.workspace = Some(ui);
    s.draft = TextEdit::new("unsent latest");
    assert!(!unselect_missing(&mut s, "another"));
    assert!(unselect_missing(&mut s, "missing"));
    let snapshot = s.workspace.as_ref().unwrap().snapshot();
    let saved = crate::workspace::decode(&crate::workspace::encode(&snapshot).unwrap()).unwrap();
    let Tab::Workspace(project) = &saved.tabs[0] else {
        panic!("workspace must remain")
    };
    assert_eq!(project.active_session_id, None);
    assert!(!project.drafts.contains_key("missing"));
    assert_eq!(
        project.drafts[crate::workspace::NO_SESSION_DRAFT_ID],
        "unsent latest"
    );
}

#[test]
fn waiting_saved_session_keeps_its_draft_until_native_binding() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(workspace("native-session", "été\n日本語🦀"));
    s.workspace = Some(ui);
    capture(&mut s);
    let Tab::Workspace(saved) = &s.workspace.as_ref().unwrap().snapshot().tabs[0] else {
        panic!()
    };
    assert_eq!(saved.drafts["native-session"], "été\n日本語🦀");
    assert!(s.commands.is_none());
}

#[test]
fn two_occurrences_keep_their_drafts_when_the_user_selects_another_tab() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.draft = TextEdit::new("Alpha local");
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(workspace("alpha", "Alpha saved"));
    ui.entries[0].binding = Some(backend("alpha"));
    let mut other = init();
    other.phase = Phase::Ready;
    other.draft = TextEdit::new("Beta\n🦀");
    let mut second = entry(
        "tab-1".into(),
        Tab::Workspace(workspace("beta", "Beta\n🦀")),
    );
    second.binding = Some(backend("beta"));
    second.cache = Some(Cache::take(&mut other));
    ui.entries.push(second);
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.frame(0.0);
    rt.update(|s, tx| select(s, "tab-1", tx));
    assert_eq!(rt.state.draft.text, "Beta\n🦀");
    rt.update(|s, tx| select(s, "tab-0", tx));
    assert_eq!(rt.state.draft.text, "Alpha local");
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(alpha) = &snapshot.tabs[0] else {
        panic!()
    };
    let Tab::Workspace(beta) = &snapshot.tabs[1] else {
        panic!()
    };
    assert_eq!(alpha.drafts["alpha"], "Alpha local");
    assert_eq!(beta.drafts["beta"], "Beta\n🦀");
}

#[test]
fn six_tabs_leave_only_the_fresh_draft_when_a_large_recall_is_suspended() {
    use crate::composer::draft::Attachment;
    use crate::transport::{Command, PromptOutcome};
    use std::sync::{Arc, Weak};

    const FILE_BYTES: usize = 5 * 1024 * 1024;

    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries.clear();
    let (send, requests) = bounded(1);
    for i in 0..6 {
        let session = format!("session-{i}");
        let fresh = format!("fresh-{i}");
        let mut item = entry(
            format!("tab-{i}"),
            Tab::Workspace(workspace(&session, &fresh)),
        );
        item.binding = Some(backend(&session));
        let mut state = init();
        state.phase = Phase::Ready;
        state.commands = Some(send.clone());
        state.draft = TextEdit::new(&fresh);
        state.composer.picker.set_attachments_supported(true);
        item.cache = Some(Cache::take(&mut state));
        ui.entries.push(item);
    }
    ui.entries[0].cache.take().unwrap().apply(&mut s);
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    let mut first: Option<Weak<[u8]>> = None;
    for i in 0..6 {
        rt.update(|s, tx| select(s, &format!("tab-{i}"), tx));
        rt.update(|s, tx| {
            s.draft.replace_text(format!("attempt-{i}"));
            for file in 0..3 {
                let bytes: Arc<[u8]> = Arc::from(vec![i as u8; FILE_BYTES]);
                if i == 0 && file == 0 {
                    first = Some(Arc::downgrade(&bytes));
                }
                assert!(s.composer.draft.attach(Attachment::Device {
                    name: format!("file-{file}"),
                    mime: "application/octet-stream".into(),
                    bytes,
                    token: None,
                }));
            }
            crate::composer::send(s, tx, false);
        });
        let Command::Prompt(prompt) = requests.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        rt.update(|s, tx| {
            crate::composer::acknowledge(s, &id, PromptOutcome::Confirmed(id.clone()));
            s.draft.replace_text(format!("fresh-{i}"));
            draft_changed(s, tx);
            assert!(crate::composer::recall::step(s, true, true, tx));
            assert_eq!(s.draft.text, format!("attempt-{i}"));
            assert_eq!(s.composer.draft.inline_usage().1, 3 * FILE_BYTES);
        });
    }
    assert!(
        first.unwrap().upgrade().is_none(),
        "inactive recall pinned an evicted payload"
    );
    for i in 0..6 {
        rt.update(|s, tx| select(s, &format!("tab-{i}"), tx));
        assert!(rt.state.composer.recall.is_none());
        assert_eq!(rt.state.draft.text, format!("fresh-{i}"));
        assert!(rt.state.composer.draft.attachments.is_empty());
    }
}

#[test]
fn polling_preserves_the_active_editor_scope_and_tab_switch_expires_it() {
    let mut s = init();
    s.phase = Phase::Ready;
    let mut ui = Ui::new();
    ui.ready = true;
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.poll = Some(crate::poll);
    let scope = rt.state.input_scope.clone();
    for _ in 0..8 {
        rt.frame(0.02);
    }
    assert!(rt.state.current_scope(&scope));
    let (x, y) = rt.find("composer").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.paste("active input");
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "active input");
    rt.update(|s, tx| new_tab(s, tx));
    assert!(!rt.state.current_scope(&scope));
    let active = rt.state.draft.text.clone();
    rt.state
        .editor(&scope, crate::screen::Editor::Composer)
        .text
        .push_str("late");
    assert_eq!(rt.state.draft.text, active);
}
