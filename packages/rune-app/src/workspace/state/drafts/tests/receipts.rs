use super::super::capture::reject_unconfirmed_for;
use super::super::delivery::deliver_draft;
use super::super::*;
use crate::workspace::state::{Backend, Tab};

#[test]
fn releasing_a_restored_receipt_saves_the_draft_without_the_hold() {
    let mut snapshot = store_snapshot_with_pending_prompt();
    snapshot.tabs.swap_remove(0);
    let Tab::Workspace(saved) = &mut snapshot.tabs[0] else {
        panic!("expected saved conversation");
    };
    saved.view.archived_for_prompt_receipts = false;
    saved.active_session_id = Some("ses_pending".into());
    let mut ui = Ui::new();
    ui.hydrate(snapshot);
    ui.fixture_ready();
    let mut s = crate::init();
    s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    s.workspace = Some(ui);
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses_pending".into();
    s.draft = rune::edit::TextEdit::new(bound(&mut s, &backend));
    assert_eq!(s.composer.unconfirmed_id(), Some("msg_pending"));
    assert_eq!(s.draft.text, "submitted");

    release_prompt(&mut s, "msg_pending");
    capture(&mut s);

    let snapshot = s.workspace.as_ref().unwrap().snapshot();
    let saved = crate::workspace::decode(&crate::workspace::encode(&snapshot).unwrap()).unwrap();
    let Tab::Workspace(open) = &saved.tabs[0] else {
        panic!("expected restored conversation");
    };
    assert!(s.composer.unconfirmed_id().is_none());
    assert!(pending_prompt_ids(&s).is_empty());
    assert!(open.view.pending_prompts.is_empty());
    assert_eq!(open.drafts["ses_pending"], "submitted");
}

#[test]
fn archived_receipt_overflow_keeps_the_current_receipt_and_saves_every_draft() {
    let mut ui = Ui::new();
    let mut saved = crate::workspace::state::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/repo".into(),
        project_name: None,
        temporary: false,
        occurrence: 0,
        workspace_id: None,
        active_session_id: Some("ses_next".into()),
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    saved.drafts.insert("ses_next".into(), "fresh draft".into());
    for index in 0..crate::workspace::state::MAX_UNCONFIRMED_LOCKS {
        saved.view.pending_prompts.insert(
            format!("ses_{index:02}"),
            crate::workspace::SavedPrompt {
                id: format!("msg_{index:012x}aaaaaaaaaaaaaa"),
                draft_fingerprint: None,
            },
        );
    }
    saved.drafts.insert("ses_00".into(), "old draft".into());
    ui.entries[0].saved = Tab::Workspace(saved);
    ui.fixture_ready();
    let mut state = crate::init();
    state.workspace = Some(ui);
    state.phase = crate::Phase::Ready;
    state.draft = rune::edit::TextEdit::new("fresh draft");
    let (sender, commands) = codenomad_client::bounded(1);
    state.commands = Some(sender);
    assert!(!prompt_receipts_full(&state));
    assert!(crate::composer::can_send(&state));
    assert!(commands.is_empty());
    let mut snapshot = state.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(saved) = &mut snapshot.tabs[0] else {
        panic!("workspace removed")
    };
    saved.view.pending_prompts.insert(
        "ses_next".into(),
        crate::workspace::SavedPrompt {
            id: "msg_00000000000000000000000000".into(),
            draft_fingerprint: None,
        },
    );
    assert!(crate::workspace::encode(&snapshot).is_err());
    let (bytes, partial) = crate::workspace::encode_for_save(&snapshot).unwrap();
    assert!(!partial);
    let restored = crate::workspace::decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &restored.tabs[0] else {
        panic!("workspace removed");
    };
    assert_eq!(saved.drafts["ses_next"], "fresh draft");
    assert_eq!(saved.drafts["ses_00"], "old draft");
    assert!(!saved.view.pending_prompts.contains_key("ses_00"));
    assert!(saved.view.pending_prompts.contains_key("ses_01"));
    assert!(saved.view.pending_prompts.contains_key("ses_next"));
    assert_eq!(
        saved.view.pending_prompts.len(),
        crate::workspace::state::MAX_UNCONFIRMED_LOCKS
    );
}

#[test]
fn closed_command_receipts_cannot_overflow_autosave_or_block_an_attachment() {
    let mut snapshot = store_snapshot_with_pending_prompt();
    let Tab::Workspace(mut archive) = snapshot.tabs.pop().unwrap() else {
        panic!("expected archive");
    };
    let mut open = archive.clone();
    open.view.archived_for_prompt_receipts = false;
    open.active_session_id = Some("ses_pending".into());
    snapshot.tabs[0] = Tab::Workspace(open);
    archive.view.pending_prompts.clear();
    archive.drafts.clear();
    for index in 0..=crate::workspace::MAX_SAVED_ARCHIVES {
        archive.folder = format!("/archive-{index}");
        archive.view.pending_commands.clear();
        archive.view.pending_commands.insert(
            format!("msg_{index:012x}aaaaaaaaaaaaaa"),
            crate::workspace::SavedCommand {
                session: "ses_command".into(),
                fingerprint: "a".repeat(64),
                draft_fingerprint: None,
                shell: true,
            },
        );
        snapshot.tabs.push(Tab::Workspace(archive.clone()));
    }

    assert!(crate::workspace::encode(&snapshot).is_err());
    let (bytes, partial) = crate::workspace::encode_for_save(&snapshot).unwrap();
    assert!(!partial);
    let restored = crate::workspace::decode(&bytes).unwrap();
    assert_eq!(restored.tabs.len(), crate::workspace::MAX_DRAFTS);
    let Tab::Workspace(saved) = &restored.tabs[0] else {
        panic!("open conversation omitted");
    };
    assert_eq!(saved.drafts["ses_pending"], "submitted");
    assert_eq!(saved.view.pending_prompts["ses_pending"].id, "msg_pending");
    let Tab::Workspace(newest) = restored.tabs.last().unwrap() else {
        panic!("newest archive omitted");
    };
    assert_eq!(newest.folder, archive.folder);
    assert_eq!(newest.view.pending_commands.len(), 1);

    let mut ui = Ui::new();
    ui.hydrate(snapshot.clone());
    ui.fixture_ready();
    let mut s = crate::init();
    s.workspace = Some(ui);
    s.composer
        .draft
        .attachments
        .push(crate::composer::draft::Attachment::Path(
            "./file.txt".into(),
        ));
    assert!(attachment_draft_admissible(&s));

    for tab in &mut snapshot.tabs[1..] {
        if let Tab::Workspace(w) = tab {
            w.drafts
                .insert("ses_command".into(), "saved command".into());
        }
    }
    let (bytes, partial) = crate::workspace::encode_for_save(&snapshot).unwrap();
    assert!(partial);
    let restored = crate::workspace::decode(&bytes).unwrap();
    assert_eq!(
        restored.tabs.len(),
        1 + crate::workspace::MAX_SAVED_ARCHIVES
    );
    assert!(matches!(&restored.tabs[1], Tab::Workspace(w) if w.folder == "/archive-1"));
    assert!(
        matches!(&restored.tabs[0], Tab::Workspace(w) if w.drafts["ses_pending"] == "submitted")
    );
}

#[test]
fn snapshot_and_closed_prompt_reconciliation_preserve_an_independent_twin() {
    use crate::transport::{Command, Event};
    let mut rt = rune::Runtime::new(
        crate::init(),
        crate::view,
        (800.0, 600.0),
        rune::Env::new(false, 1.0),
    );
    let mut ui = Ui::new();
    ui.fixture_ready();
    rt.state.workspace = Some(ui);
    rt.state.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    let project = crate::catalog::Project {
        id: "ws".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses_same".into();
    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    bound(&mut rt.state, &backend);
    let (cmd_tx, cmd_rx) = codenomad_client::bounded(1);
    rt.state.commands = Some(cmd_tx);
    rt.state.phase = crate::Phase::Ready;
    rt.state.draft = rune::edit::TextEdit::new("same text");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt");
    };
    let id = prompt.id.unwrap();
    let inflight = rt.state.workspace.as_ref().unwrap().snapshot();
    let encoded = crate::workspace::encode(&inflight).unwrap();
    let inflight = crate::workspace::decode(&encoded).unwrap();
    let Tab::Workspace(owner) = &inflight.tabs[inflight.active.unwrap()] else {
        panic!("expected owner");
    };
    assert_eq!(owner.drafts["ses_same"], "same text");
    assert_eq!(owner.view.pending_prompts["ses_same"].id, id);

    let mut twin = owner.clone();
    twin.occurrence = 1;
    twin.view.pending_prompts.clear();
    let mut closed = owner.clone();
    closed.view.archived_for_prompt_receipts = true;
    let archived = crate::workspace::Snapshot {
        tabs: vec![Tab::Workspace(twin), Tab::Workspace(closed)],
        active: Some(0),
        ..inflight
    };
    let archived = crate::workspace::decode(&crate::workspace::encode(&archived).unwrap()).unwrap();
    let mut restored = Ui::new();
    restored.hydrate(archived);
    restored.fixture_ready();
    let mut second = crate::init();
    second.workspace = Some(restored);
    second.draft = rune::edit::TextEdit::new("same text");
    let ui = second.workspace.as_mut().unwrap();
    ui.entries[0].binding = Some(backend);
    let (out, incoming) = codenomad_client::bounded(1);
    second.incoming = Some(incoming);
    assert!(has_unconfirmed(&second));
    out.try_send(Event::Message(crate::Message {
        id: id.clone(),
        role: "user".into(),
        body: "same text".into(),
        completed: true,
        usage: None,
        parts: vec![],
    }))
    .unwrap();
    crate::chat::events::poll_chat(&mut second, 64);
    assert!(!has_unconfirmed(&second));
    assert_eq!(second.draft.text, "same text");
    let snapshot = second.workspace.as_ref().unwrap().snapshot();
    assert_eq!(snapshot.tabs.len(), 1);
    let Tab::Workspace(twin) = &snapshot.tabs[0] else {
        panic!("expected twin")
    };
    assert_eq!(twin.drafts["ses_same"], "same text");

    let (out, incoming) = codenomad_client::bounded(1);
    rt.state.incoming = Some(incoming);
    out.try_send(Event::PromptAcknowledged {
        attempted: id,
        outcome: crate::transport::PromptOutcome::Rejected,
    })
    .unwrap();
    crate::workspace::state::settle_prompt_receipts_for_finish(&mut rt.state);
    capture(&mut rt.state);
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(saved) = &snapshot.tabs[0] else {
        panic!("expected workspace")
    };
    assert!(saved.view.pending_prompts.is_empty());
    assert_eq!(saved.drafts["ses_same"], "same text");
}

#[test]
fn settled_receipt_does_not_remove_other_archived_drafts_on_reload() {
    let mut snapshot = store_snapshot_with_pending_prompt();
    let Tab::Workspace(owner) = &mut snapshot.tabs[1] else {
        panic!("expected archive");
    };
    owner
        .drafts
        .insert("ses_other".into(), "independent draft".into());
    let owner = owner.clone();
    let mut ui = Ui::new();
    ui.hydrate(snapshot);
    let mut s = crate::init();
    reject_unconfirmed_for(&mut s, &mut ui, &owner, "ses_pending", "msg_pending");
    let mut reloaded = Ui::new();
    reloaded.hydrate(
        crate::workspace::decode(&crate::workspace::encode(&ui.snapshot()).unwrap()).unwrap(),
    );
    assert_eq!(reloaded.closed[0].drafts["ses_pending"], "submitted");
    assert_eq!(reloaded.closed[0].drafts["ses_other"], "independent draft");
    assert!(reloaded.closed[0].view.pending_prompts.is_empty());
}

#[test]
fn same_session_rebind_keeps_the_old_receipt_channel() {
    use crate::transport::{Command, Event, PromptOutcome};
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let project = crate::catalog::Project {
        id: "ws".into(),
        path: "/repo".into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut s, &project);
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses_same".into();
    bound(&mut s, &backend);
    s.show_chat();
    let (sender, commands) = codenomad_client::bounded(1);
    let (out, incoming) = codenomad_client::bounded(1);
    s.phase = crate::Phase::Ready;
    s.commands = Some(sender);
    s.incoming = Some(incoming);
    s.draft = rune::edit::TextEdit::new("waiting on receipt");
    let mut rt = rune::Runtime::new(s, crate::view, (800.0, 600.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt) = commands.try_recv().unwrap() else {
        panic!("expected prompt");
    };
    let id = prompt.id.unwrap();
    let draft = bound(&mut rt.state, &backend);
    rt.state.draft = rune::edit::TextEdit::new(draft);
    assert!(!rt.state.composer.pending());
    assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
    assert!(prompt_post_pending(&rt.state, &id));
    out.try_send(Event::PromptAcknowledged {
        attempted: id.clone(),
        outcome: PromptOutcome::Rejected,
    })
    .unwrap();
    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.0, tx);
    });
    assert!(rt.state.composer.unconfirmed_id().is_none());
    assert!(!prompt_post_pending(&rt.state, &id));
    assert_eq!(rt.state.draft.text, "waiting on receipt");
    assert!(rt.state.composer.send_error);
}

#[test]
fn sibling_confirmation_survives_the_original_tabs_lost_receipt() {
    use crate::transport::{Command, PromptOutcome};
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let project = crate::catalog::Project {
        id: "ws".into(),
        path: "/repo".into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut s, &project);
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses_same".into();
    bound(&mut s, &backend);
    let (sender, commands) = codenomad_client::bounded(1);
    s.commands = Some(sender);
    s.phase = crate::Phase::Ready;
    s.draft = rune::edit::TextEdit::new("confirmed in sibling");
    let mut rt = rune::Runtime::new(s, crate::view, (800.0, 600.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt) = commands.try_recv().unwrap() else {
        panic!("expected prompt");
    };
    let id = prompt.id.unwrap();
    let first = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(crate::workspace::new_tab);
    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    bound(&mut rt.state, &backend);
    assert!(prompt_post_pending(&rt.state, &id));
    confirm_unconfirmed(&mut rt.state, &id);
    rt.update(|s, tx| crate::workspace::select(s, &first, tx));
    crate::composer::acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
    assert!(rt.state.composer.unconfirmed_id().is_none());
    assert!(rt.state.draft.text.is_empty());
}

#[test]
fn confirmed_departed_command_clears_its_own_draft_only() {
    let mut snapshot = store_snapshot_with_pending_prompt();
    let Tab::Workspace(owner) = &mut snapshot.tabs[1] else {
        panic!("expected archive");
    };
    owner.view.pending_prompts.clear();
    owner.view.pending_commands.insert(
        "msg_command".into(),
        crate::workspace::SavedCommand {
            session: "ses_pending".into(),
            fingerprint: codenomad_client::speech::sha256_bytes_hex(b"review\0first"),
            draft_fingerprint: Some(saved_draft_fingerprint(owner, "ses_pending")),
            shell: false,
        },
    );
    let mut twin = owner.clone();
    twin.view.pending_commands.clear();
    twin.view.archived_for_prompt_receipts = false;
    snapshot.tabs[0] = Tab::Workspace(twin);
    let mut ui = Ui::new();
    ui.hydrate(snapshot);
    finish_saved_command_for(None, &mut ui, "msg_command", true);
    assert!(!ui.closed[0].drafts.contains_key("ses_pending"));
    let Tab::Workspace(twin) = &ui.entries[0].saved else {
        panic!("expected twin");
    };
    assert_eq!(twin.drafts["ses_pending"], "submitted");
}

#[test]
fn restored_slash_receipt_holds_only_the_exact_command() {
    let fingerprint = codenomad_client::speech::sha256_bytes_hex(b"review\0first");
    let mut snapshot = store_snapshot_with_pending_prompt();
    let Tab::Workspace(saved) = &mut snapshot.tabs[1] else {
        panic!("expected archive");
    };
    saved.view.pending_commands.insert(
        "msg_slash".into(),
        crate::workspace::SavedCommand {
            session: "ses_pending".into(),
            fingerprint: fingerprint.clone(),
            draft_fingerprint: None,
            shell: false,
        },
    );
    saved.view.pending_prompts.clear();
    let mut active = saved.clone();
    active.view = Default::default();
    active.drafts.clear();
    active.active_session_id = Some("ses_pending".into());
    snapshot.tabs[0] = Tab::Workspace(active);
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::decode(&crate::workspace::encode(&snapshot).unwrap()).unwrap());
    let mut state = crate::init();
    state.workspace = Some(ui);
    state.draft = rune::edit::TextEdit::new("/review first");
    assert!(crate::workspace::state::matches_saved_command(
        &state,
        &fingerprint
    ));
    assert!(!crate::workspace::state::matches_saved_command(
        &state,
        &codenomad_client::speech::sha256_bytes_hex(b"review\0second"),
    ));
    let ui = state.workspace.as_mut().unwrap();
    ui.closed[0].view.pending_commands.insert(
        "msg_shell".into(),
        crate::workspace::SavedCommand {
            session: "ses_pending".into(),
            fingerprint: codenomad_client::speech::sha256_bytes_hex(b"\0dir"),
            draft_fingerprint: None,
            shell: true,
        },
    );
    let mut reloaded = Ui::new();
    reloaded.hydrate(
        crate::workspace::decode(&crate::workspace::encode(&ui.snapshot()).unwrap()).unwrap(),
    );
    state.workspace = Some(reloaded);
    state.composer.shell_mode = true;
    state.draft = rune::edit::TextEdit::new("dir");
    assert!(crate::composer::command_held(&state));
    state.messages.push(
        crate::Message {
            id: "msg_shell".into(),
            role: "shell".into(),
            body: "dir".into(),
            completed: true,
            usage: None,
            parts: vec![],
        }
        .into(),
    );
    crate::composer::reconcile(&mut state);
    assert!(!crate::composer::command_held(&state));
    assert_eq!(state.draft.text, "dir");
}

#[test]
fn shell_confirmation_prevents_capture_from_recreating_the_receipt() {
    use crate::transport::{Command, Event, PromptOutcome};
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let project = crate::catalog::Project {
        id: "ws".into(),
        path: "/repo".into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut s, &project);
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses_same".into();
    bound(&mut s, &backend);
    s.show_chat();
    let (sender, commands) = codenomad_client::bounded(1);
    s.phase = crate::Phase::Ready;
    s.commands = Some(sender);
    s.composer.shell_mode = true;
    s.draft = rune::edit::TextEdit::new("dir");
    s.composer
        .draft
        .attach(crate::composer::draft::Attachment::Skill {
            id: "review".into(),
            name: "Review".into(),
        });
    let mut rt = rune::Runtime::new(s, crate::view, (800.0, 600.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Shell { attempt, .. } = commands.try_recv().unwrap() else {
        panic!("expected shell");
    };
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(owner) = &snapshot.tabs[0] else {
        panic!("expected workspace");
    };
    assert_eq!(owner.drafts["ses_same"], "dir");
    assert!(owner.view.shell_drafts.contains("ses_same"));
    assert!(owner.attachment_drafts.contains("ses_same"));

    rt.state.messages.push(
        crate::Message {
            id: attempt.clone(),
            role: "shell".into(),
            body: "dir".into(),
            completed: true,
            usage: None,
            parts: vec![],
        }
        .into(),
    );
    crate::composer::reconcile(&mut rt.state);
    rt.state.draft = rune::edit::TextEdit::new("new draft");
    capture(&mut rt.state);
    crate::composer::acknowledge(&mut rt.state, &attempt, PromptOutcome::Unconfirmed);
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(owner) = &snapshot.tabs[0] else {
        panic!("expected workspace");
    };
    assert!(owner.view.pending_commands.is_empty());
    assert_eq!(owner.drafts["ses_same"], "new draft");

    rt.state.composer.shell_mode = true;
    rt.state.draft = rune::edit::TextEdit::new("x".repeat(33 * 1024));
    let (out, incoming) = codenomad_client::bounded(2);
    rt.state.incoming = Some(incoming);
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Shell { attempt, .. } = commands.try_recv().unwrap() else {
        panic!("expected shell");
    };
    let mut other = backend.clone();
    other.session = "ses_other".into();
    let draft = bound(&mut rt.state, &other);
    rt.state.draft = rune::edit::TextEdit::new(draft);
    assert!(crate::workspace::state::tabs::close_blocked(&rt.state, 0));
    out.try_send(Event::PromptAcknowledged {
        attempted: attempt.clone(),
        outcome: PromptOutcome::Confirmed(attempt),
    })
    .unwrap();
    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.0, tx);
    });
    assert!(!crate::workspace::state::tabs::close_blocked(&rt.state, 0));
    assert_eq!(bound(&mut rt.state, &backend), "");
    assert!(!rt.state.composer.shell_mode);
    assert_eq!(rt.state.composer.draft.attachments.len(), 1);
}

#[test]
fn accepted_commands_keep_parked_attachments_when_settled_offscreen() {
    for shell in [true, false] {
        let mut snapshot = store_snapshot_with_pending_prompt();
        let Tab::Workspace(owner) = &mut snapshot.tabs[1] else {
            panic!("expected archive");
        };
        let edit = rune::edit::TextEdit::new("submitted");
        let mut draft = Draft::default();
        draft.attach(crate::composer::draft::Attachment::Skill {
            id: "review".into(),
            name: "Review".into(),
        });
        owner.attachment_parts.insert(
            "ses_pending".into(),
            SavedParts::capture(&draft, false, &edit).unwrap(),
        );
        owner.attachment_drafts.insert("ses_pending".into());
        owner.view.shell_drafts.insert("ses_pending".into());
        let fingerprint = saved_draft_fingerprint(owner, "ses_pending");
        owner.view.pending_commands.insert(
            "msg_shell".into(),
            crate::workspace::SavedCommand {
                session: "ses_pending".into(),
                fingerprint: codenomad_client::speech::sha256_bytes_hex(b"\0submitted"),
                draft_fingerprint: Some(fingerprint),
                shell,
            },
        );
        let mut open = owner.clone();
        open.view = Default::default();
        open.drafts.clear();
        open.attachment_drafts.clear();
        open.attachment_parts.clear();
        snapshot.tabs[0] = Tab::Workspace(open);
        let mut ui = Ui::new();
        ui.hydrate(snapshot);
        let scope = crate::workspace::state::ProjectScope::from_workspace(&ui.closed[0]);
        sync_pending_closed_projections(&mut ui, &scope, "ses_pending");
        let Tab::Workspace(projected) = &ui.entries[0].saved else {
            panic!("expected projection");
        };
        assert_eq!(projected.drafts["ses_pending"], "submitted");
        finish_saved_command_for(None, &mut ui, "msg_shell", true);
        let owner = &ui.closed[0];
        assert!(!owner.drafts.contains_key("ses_pending"));
        assert!(!owner.view.shell_drafts.contains("ses_pending"));
        let (remaining, _) = owner.attachment_parts["ses_pending"].restore();
        assert_eq!(remaining.attachments, draft.attachments);
        let Tab::Workspace(projected) = &ui.entries[0].saved else {
            panic!("expected projection");
        };
        assert!(!projected.drafts.contains_key("ses_pending"));
    }
}

#[test]
fn closed_prompt_moves_once_and_forgetting_recents_keeps_its_receipt() {
    let mut archived = store_snapshot_with_pending_prompt();
    let mut ui = Ui::new();
    ui.hydrate(archived.clone());
    ui.fixture_ready();
    let mut s = crate::init();
    s.workspace = Some(ui);
    assert!(crate::workspace::state::remove_closed_recent(
        &mut s, "/repo"
    ));
    assert!(crate::workspace::state::workspace_recent_folders(&s).is_empty());
    archived = s.workspace.as_ref().unwrap().snapshot();
    let encoded = crate::workspace::encode(&archived).unwrap();
    let mut restored = Ui::new();
    restored.hydrate(crate::workspace::decode(&encoded).unwrap());
    assert!(restored.closed[0].view.hidden_from_recents);
    let mut current = restored.closed[0].clone();
    current.view = Default::default();
    current.drafts.clear();
    restored.entries[0] = crate::workspace::state::entry("tab-0".into(), Tab::Workspace(current));
    restored.entries[0]
        .pending_drafts
        .insert("ses_pending".into());
    let scope = crate::workspace::state::ProjectScope::from_workspace(&restored.closed[0]);
    sync_pending_closed_projections(&mut restored, &scope, "ses_pending");
    let snapshot = restored.snapshot();
    let Tab::Workspace(reopened) = &snapshot.tabs[0] else {
        panic!("expected workspace")
    };
    assert!(!reopened.drafts.contains_key("ses_pending"));
    let mut reloaded = Ui::new();
    reloaded
        .hydrate(crate::workspace::decode(&crate::workspace::encode(&snapshot).unwrap()).unwrap());
    assert!(reloaded.entries[0].pending_drafts.contains("ses_pending"));
    let mut restored = reloaded;
    deliver_draft(&mut restored, "ses_pending");
    let Tab::Workspace(current) = &restored.entries[0].saved else {
        panic!("workspace removed");
    };
    assert_eq!(current.drafts["ses_pending"], "submitted");
    assert_eq!(
        current.view.pending_prompts["ses_pending"].id,
        "msg_pending"
    );
    assert!(restored.closed[0].view.pending_prompts.is_empty());
    assert!(crate::workspace::encode(&restored.snapshot()).is_ok());
}

#[test]
fn reload_does_not_infer_archive_provenance_from_equal_drafts() {
    let mut snapshot = store_snapshot_with_pending_prompt();
    let Tab::Workspace(last) = &snapshot.tabs[1] else {
        panic!("expected archive");
    };
    let mut twin = last.clone();
    twin.occurrence = 1;
    twin.view.pending_prompts = [(
        "ses_other".into(),
        crate::workspace::SavedPrompt {
            id: "msg_other".into(),
            draft_fingerprint: None,
        },
    )]
    .into();
    let mut opened = last.clone();
    opened.view = Default::default();
    opened.drafts.clear();
    snapshot.tabs[0] = Tab::Workspace(opened);
    snapshot.tabs.insert(1, Tab::Workspace(twin));
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::decode(&crate::workspace::encode(&snapshot).unwrap()).unwrap());
    deliver_draft(&mut ui, "ses_pending");
    assert_eq!(ui.closed[0].drafts["ses_pending"], "submitted");
    let mut state = crate::init();
    let Tab::Workspace(opened) = &ui.entries[0].saved else {
        panic!("expected workspace");
    };
    let opened = opened.clone();
    confirm_unconfirmed_for(&mut state, &mut ui, &opened, "ses_pending", "msg_pending");
    assert_eq!(ui.closed[0].drafts["ses_pending"], "submitted");
}

fn store_snapshot_with_pending_prompt() -> crate::workspace::Snapshot {
    crate::workspace::decode(
        br#"{
      "version":1,"revision":0,"savedAt":0,"layout":{},
      "session":{"activeTabIndex":0,"tabs":[
        {"kind":"blank"},
        {"kind":"workspace","folder":"/repo","drafts":{"ses_pending":"submitted"},
         "archivedForPromptReceipts":true,"pendingPrompts":{"ses_pending":{"id":"msg_pending"}}}
      ]}
    }"#,
    )
    .unwrap()
}
