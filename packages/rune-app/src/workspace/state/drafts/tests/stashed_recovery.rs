use super::super::*;
use crate::workspace::NO_SESSION_DRAFT_ID;
use crate::workspace::state::{Backend, Tab};

#[test]
fn unselect_and_rebind_drain_queued_confirmation_before_session_deleted_recovery() {
    use crate::transport::{Command, Event, PromptOutcome};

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
    backend.session = "ses-unselect".into();
    let (cmd_tx, cmd_rx) = codenomad_client::bounded(8);
    let (ev_tx, ev_rx) = codenomad_client::bounded(8);
    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    let _ = bound(&mut rt.state, &backend);
    rt.state.phase = crate::Phase::Ready;
    rt.state.commands = Some(cmd_tx.clone());
    rt.state.incoming = Some(ev_rx);
    rt.state.draft = rune::edit::TextEdit::new("confirmed before unselect");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_id = prompt.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt.state, &attempt_id, PromptOutcome::Unconfirmed);
    capture(&mut rt.state);

    // Queue InboxDelta confirmation ahead of SessionDeleted, then unselect the session.
    ev_tx
        .try_send(Event::InboxDelta(
            codenomad_client::inbox::InboxDelta::Removed(attempt_id),
        ))
        .unwrap();
    ev_tx.try_send(Event::SessionDeleted).unwrap();
    assert!(crate::workspace::unselect_session(
        &mut rt.state,
        "ses-unselect"
    ));
    let ui = rt.state.workspace.as_ref().unwrap();
    let resurrected_unselect = ui.entries.iter().any(|e| {
        matches!(&e.saved, Tab::Workspace(w) if w.drafts.values().any(|t| t == "confirmed before unselect"))
    });
    assert!(
        !resurrected_unselect,
        "unselect_session must process queued InboxDelta confirmation before SessionDeleted recovery"
    );

    // Repeat the same check when switching sessions via bound_with_adopt.
    let (ev_tx2, ev_rx2) = codenomad_client::bounded(8);
    backend.session = "ses-rebind-a".into();
    let _ = bound(&mut rt.state, &backend);
    rt.state.phase = crate::Phase::Ready;
    rt.state.commands = Some(cmd_tx.clone());
    rt.state.incoming = Some(ev_rx2);
    rt.state.draft = rune::edit::TextEdit::new("confirmed before rebind");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt2) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_id2 = prompt2.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt.state, &attempt_id2, PromptOutcome::Unconfirmed);
    capture(&mut rt.state);

    ev_tx2
        .try_send(Event::InboxDelta(
            codenomad_client::inbox::InboxDelta::Removed(attempt_id2),
        ))
        .unwrap();
    ev_tx2.try_send(Event::SessionDeleted).unwrap();
    let mut next_backend = backend.clone();
    next_backend.session = "ses-rebind-b".into();
    let _ = bound(&mut rt.state, &next_backend);

    let ui = rt.state.workspace.as_ref().unwrap();
    let resurrected_rebind = ui.entries.iter().any(|e| {
        matches!(&e.saved, Tab::Workspace(w) if w.drafts.values().any(|t| t == "confirmed before rebind"))
    });
    assert!(
        !resurrected_rebind,
        "bound_with_adopt must process queued InboxDelta confirmation before SessionDeleted recovery"
    );

    // Also test the real bound-conversation path where InboxDelta arrives on the Reader lane
    // while SessionDeleted arrives on s.incoming before leaving via unselect_session / bound.
    let (ev_tx3, ev_rx3) = codenomad_client::bounded(8);
    let (mut reader3, lane3) = crate::chat::reader::Reader::fixture_open();
    reader3.install(false);
    let gen3 = reader3.generation();
    backend.session = "ses-reader-lane".into();
    let _ = bound(&mut rt.state, &backend);
    rt.state.phase = crate::Phase::Ready;
    rt.state.commands = Some(cmd_tx);
    rt.state.incoming = Some(ev_rx3);
    rt.state.reader = Some(reader3);
    rt.state.draft = rune::edit::TextEdit::new("confirmed via reader lane");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt3) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_id3 = prompt3.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt.state, &attempt_id3, PromptOutcome::Unconfirmed);
    capture(&mut rt.state);

    lane3
        .events
        .try_send((
            gen3,
            0,
            Event::InboxDelta(codenomad_client::inbox::InboxDelta::Removed(attempt_id3)),
        ))
        .unwrap();
    ev_tx3.try_send(Event::SessionDeleted).unwrap();
    let mut next_backend3 = backend.clone();
    next_backend3.session = "ses-reader-next".into();
    let _ = bound(&mut rt.state, &next_backend3);

    let ui = rt.state.workspace.as_ref().unwrap();
    let resurrected_reader = ui.entries.iter().any(|e| {
        matches!(&e.saved, Tab::Workspace(w) if w.drafts.values().any(|t| t == "confirmed via reader lane"))
    });
    assert!(
        !resurrected_reader,
        "bound_with_adopt must drain queued InboxDelta confirmations from the Reader lane before SessionDeleted recovery"
    );
}

#[test]
fn stashed_projection_and_project_name_budget_in_deferred_fallback() {
    let make_ws = |folder: &str, active: Option<&str>, drafts: &[(&str, &str)]| {
        crate::workspace::state::Workspace {
            backend_id: None,
            server_id: None,
            folder: folder.into(),
            project_name: None,
            temporary: false,
            occurrence: 1,
            workspace_id: None,
            active_session_id: active.map(str::to_owned),
            drafts: drafts
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        }
    };
    // Medium #2: a stashed temporary tab holding a pending projection must count toward
    // projected_count in snapshot_with_stashed so the deferred closed draft is not duplicated
    // under __no_session_draft__.
    let mut ui = Ui::new();
    ui.fixture_ready();
    let mut closed_ws = make_ws(
        "/tmp/stashed-proj",
        Some("ses-del"),
        &[("ses-del", "only once")],
    );
    closed_ws.temporary = true;
    let scope = crate::workspace::state::ProjectScope::from_workspace(&closed_ws);
    ui.closed.push(closed_ws.clone());
    ui.closed_restored.push(Default::default());
    ui.closed_derived_from.push(Default::default());
    ui.closed_unconfirmed_attempts.push(Default::default());
    ui.closed_pending_deleted
        .push((scope.clone(), "ses-del".into()));

    let mut stashed_entry =
        crate::workspace::state::entry("tab-stashed".into(), Tab::Workspace(closed_ws.clone()));
    stashed_entry.pending_drafts.insert("ses-del".into());
    let stashed = crate::workspace::state::StashedTemporary {
        tab_key: "tab-stashed".into(),
        original_index: 0,
        was_active: true,
        created_blank_key: Some("tab-0".into()),
        project: crate::catalog::Project {
            id: "ws-stashed".into(),
            path: "/tmp/stashed-proj".into(),
            temporary: true,
        },
        backend: Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        folder: "/tmp/stashed-proj".into(),
        backend_id: None,
        server_id: None,
        entry: stashed_entry,
        return_focus: None,
    };
    let snap = ui.snapshot_with_stashed(Some(&stashed));
    let local_copies = snap
        .tabs
        .iter()
        .filter(
            |tab| matches!(tab, Tab::Workspace(w) if w.drafts.contains_key(NO_SESSION_DRAFT_ID)),
        )
        .count();
    assert_eq!(
        local_copies, 0,
        "stashed temporary tab already projecting the closed draft must not duplicate it under __no_session_draft__"
    );

    // Also verify that if archive A (which stashed projected) is removed by confirmation while
    // stashed, leaving archive B in ui.closed, snapshot_with_stashed clears stale A and
    // persists B instead of letting the stale pending_drafts marker skip B.
    let mut closed_b = make_ws(
        "/tmp/stashed-proj",
        Some("ses-del"),
        &[("ses-del", "archive B")],
    );
    closed_b.temporary = true;
    ui.closed = vec![closed_b];
    let snap_resync = ui.snapshot_with_stashed(Some(&stashed));
    let Tab::Workspace(stashed_snap_w) = &snap_resync.tabs[0] else {
        panic!("expected stashed workspace tab")
    };
    assert_eq!(
        stashed_snap_w.drafts.get("ses-del").map(String::as_str),
        Some("archive B"),
        "snapshot_with_stashed must replace stale stashed projection A with surviving archive B"
    );
    assert!(
        !stashed_snap_w.drafts.contains_key(NO_SESSION_DRAFT_ID),
        "surviving archive B projected onto the stashed tab must not also duplicate under __no_session_draft__"
    );

    // Medium #3: an optional project_name that pushes snapshot_string_units close to
    // MAX_STRINGS must yield to a deferred closed_pending_deleted draft.
    let mut ui2 = Ui::new();
    ui2.fixture_ready();
    let mut tab_a = make_ws("/repo/a", Some("ses-a"), &[("ses-a", &"a".repeat(32_000))]);
    tab_a.project_name = Some("N".repeat(200));
    let tab_b = make_ws(
        "/repo/b",
        Some("ses-b"),
        &[
            ("ses-b", &"b".repeat(32_000)),
            ("ses-b2", &"c".repeat(32_000)),
            ("ses-b3", &"e".repeat(2_000)),
        ],
    );
    ui2.entries = vec![
        crate::workspace::state::entry("tab-0".into(), Tab::Workspace(tab_a.clone())),
        crate::workspace::state::entry("tab-1".into(), Tab::Workspace(tab_b)),
    ];
    ui2.active = 0;
    // Closed draft for /repo/a fits only once tab_a.project_name (200 UTF-16 units) is dropped.
    let current_u = crate::workspace::snapshot_string_units(&ui2.snapshot()).unwrap();
    let remaining_with_name = crate::workspace::MAX_STRINGS.saturating_sub(current_u);
    assert!(
        remaining_with_name < 200,
        "expected budget headroom with project_name < 200, got {remaining_with_name}"
    );
    let key_u = NO_SESSION_DRAFT_ID.encode_utf16().count();
    let draft_len = remaining_with_name.saturating_sub(key_u) + 80;
    let deferred_text = "d".repeat(draft_len);
    let closed_a = make_ws("/repo/a", Some("ses-gone"), &[("ses-gone", &deferred_text)]);
    let scope_a = crate::workspace::state::ProjectScope::from_workspace(&closed_a);
    ui2.closed.push(closed_a);
    ui2.closed_restored.push(Default::default());
    ui2.closed_derived_from.push(Default::default());
    ui2.closed_unconfirmed_attempts.push(Default::default());
    ui2.closed_pending_deleted
        .push((scope_a, "ses-gone".into()));

    let snap2 = ui2.snapshot();
    let Tab::Workspace(saved_a) = &snap2.tabs[0] else {
        panic!("expected workspace tab")
    };
    assert_eq!(
        saved_a.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some(deferred_text.as_str()),
        "deferred closed draft must fit by yielding optional project_name"
    );
    assert!(
        saved_a.project_name.is_none(),
        "optional project_name must be dropped when its budget is needed for the deferred draft"
    );
    assert!(
        crate::workspace::encode(&snap2).is_ok(),
        "resulting snapshot must still encode cleanly within v1 bounds"
    );
}

#[test]
fn stashed_sibling_projections_preserve_both_archives_and_resync_on_restore() {
    let make_ws = |folder: &str, active: Option<&str>, drafts: &[(&str, &str)]| {
        crate::workspace::state::Workspace {
            backend_id: None,
            server_id: None,
            folder: folder.into(),
            project_name: None,
            temporary: true,
            occurrence: 1,
            workspace_id: None,
            active_session_id: active.map(str::to_owned),
            drafts: drafts
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        }
    };

    let mut rt = rune::Runtime::new(
        crate::init(),
        crate::view,
        (800.0, 600.0),
        rune::Env::new(false, 1.0),
    );
    let mut ui = Ui::new();
    ui.fixture_ready();
    let closed_a = make_ws(
        "/tmp/two-proj",
        Some("ses-del"),
        &[("ses-del", "archive A")],
    );
    let closed_b = make_ws(
        "/tmp/two-proj",
        Some("ses-del"),
        &[("ses-del", "archive B")],
    );
    let scope = crate::workspace::state::ProjectScope::from_workspace(&closed_a);
    // Push B first, A second so newest-first order is [A, B].
    ui.closed.push(closed_b.clone());
    ui.closed_restored.push(Default::default());
    ui.closed_derived_from.push(Default::default());
    ui.closed_unconfirmed_attempts.push(Default::default());
    ui.closed.push(closed_a.clone());
    ui.closed_restored.push(Default::default());
    ui.closed_derived_from.push(Default::default());
    ui.closed_unconfirmed_attempts.push(Default::default());
    ui.closed_pending_deleted
        .push((scope.clone(), "ses-del".into()));

    // Tab 0 projected A and is stashed; Tab 1 stays open projecting B.
    let mut open_entry =
        crate::workspace::state::entry("tab-open".into(), Tab::Workspace(closed_b.clone()));
    open_entry.pending_drafts.insert("ses-del".into());
    ui.entries = vec![open_entry];
    ui.active = 0;

    let mut stashed_entry =
        crate::workspace::state::entry("tab-stashed".into(), Tab::Workspace(closed_a.clone()));
    stashed_entry.pending_drafts.insert("ses-del".into());
    let stashed = crate::workspace::state::StashedTemporary {
        tab_key: "tab-stashed".into(),
        original_index: 0,
        was_active: true,
        created_blank_key: None,
        project: crate::catalog::Project {
            id: "ws-two".into(),
            path: "/tmp/two-proj".into(),
            temporary: true,
        },
        backend: Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        folder: "/tmp/two-proj".into(),
        backend_id: None,
        server_id: None,
        entry: stashed_entry,
        return_focus: None,
    };

    let snap_both = ui.snapshot_with_stashed(Some(&stashed));
    let mut persisted_texts: Vec<&str> = snap_both
        .tabs
        .iter()
        .filter_map(|tab| match tab {
            Tab::Workspace(w) => w.drafts.get("ses-del").map(String::as_str),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .collect();
    persisted_texts.sort_unstable();
    assert_eq!(
        persisted_texts,
        vec!["archive A", "archive B"],
        "stashing tab 0 while tab 1 projects archive B must persist both A and B without duplicating B or dropping A"
    );
    let fallback_copies = snap_both
        .tabs
        .iter()
        .filter(
            |tab| matches!(tab, Tab::Workspace(w) if w.drafts.contains_key(NO_SESSION_DRAFT_ID)),
        )
        .count();
    assert_eq!(fallback_copies, 0);

    // Now archive A is confirmed/removed while tab 0 is still stashed, leaving only B.
    ui.closed.pop();
    ui.closed_restored.pop();
    ui.closed_derived_from.pop();
    ui.closed_unconfirmed_attempts.pop();

    let snap_one = ui.snapshot_with_stashed(Some(&stashed));
    let surviving_texts: Vec<&str> = snap_one
        .tabs
        .iter()
        .filter_map(|tab| match tab {
            Tab::Workspace(w) => w.drafts.get("ses-del").map(String::as_str),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .collect();
    assert_eq!(
        surviving_texts,
        vec!["archive B"],
        "snapshot_with_stashed must drop stale A and persist surviving archive B once across open + stashed tabs"
    );

    // On discard refusal (e.g. HTTP 409), restore_stashed must resync the restored tab so
    // ordinary snapshots never resurrect stale A either.
    rt.state.workspace = Some(ui);
    rt.state.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    rt.update(|s, tx| {
        let _ = crate::workspace::state::restore_stashed(s, stashed, false, tx);
    });
    let snap_after_restore = rt.state.workspace.as_ref().unwrap().snapshot();
    let restored_texts: Vec<&str> = snap_after_restore
        .tabs
        .iter()
        .filter_map(|tab| match tab {
            Tab::Workspace(w) => w.drafts.get("ses-del").map(String::as_str),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .collect();
    assert_eq!(
        restored_texts,
        vec!["archive B"],
        "restore_stashed must resync pending closed projections so stale archive A cannot be persisted after 409"
    );
}

#[test]
fn closing_active_tab_settles_queued_reader_sync_confirmation_before_session_deleted_invalidation()
{
    use crate::transport::{Command, Event, PromptOutcome};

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
        id: "ws-close-sync".into(),
        path: "/repo/close-sync".into(),
        temporary: false,
    };
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws-close-sync".into();
    backend.session = "ses-close-sync".into();
    let (cmd_tx, cmd_rx) = codenomad_client::bounded(8);
    let (ev_tx, ev_rx) = codenomad_client::bounded(8);
    let (mut reader, lane) = crate::chat::reader::Reader::fixture_open();
    reader.install(false);
    let reader_gen = reader.generation();

    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    let _ = bound(&mut rt.state, &backend);
    rt.state.phase = crate::Phase::Ready;
    rt.state.commands = Some(cmd_tx);
    rt.state.incoming = Some(ev_rx);
    rt.state.reader = Some(reader);
    rt.state.draft = rune::edit::TextEdit::new("confirmed via reader sync");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_id = prompt.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt.state, &attempt_id, PromptOutcome::Unconfirmed);
    capture(&mut rt.state);

    // Queue ReaderSync confirmation on the Reader lane and SessionDeleted on incoming;
    // closing the active tab must settle the ReaderSync user confirmation even though
    // incoming SessionDeleted invalidates the reader first.
    lane.events
        .try_send((
            reader_gen,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: vec![
                        crate::Message {
                            usage: None,
                            id: attempt_id,
                            role: "user".into(),
                            completed: true,
                            body: "confirmed via reader sync".into(),
                            parts: vec![],
                        }
                        .into(),
                    ],
                    older: None,
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    ev_tx.try_send(Event::SessionDeleted).unwrap();

    let active_key = rt.state.workspace.as_ref().unwrap().entries[0].key.clone();
    rt.update(|s, tx| crate::workspace::close(s, &active_key, tx));

    let ui = rt.state.workspace.as_ref().unwrap();
    let resurrected_open = ui.entries.iter().any(|e| {
        matches!(&e.saved, Tab::Workspace(w) if w.drafts.values().any(|t| t == "confirmed via reader sync"))
    });
    let resurrected_closed = ui
        .closed
        .iter()
        .any(|w| w.drafts.values().any(|t| t == "confirmed via reader sync"));
    assert!(
        !resurrected_open && !resurrected_closed,
        "closing active tab must settle queued ReaderSync confirmation before SessionDeleted recovery"
    );

    // Repeat with a ReaderSync already parked in deferred_sync, discarded by suspend() before
    // SessionDeleted arrives on close.
    let (cmd_tx2, cmd_rx2) = codenomad_client::bounded(8);
    let (ev_tx2, ev_rx2) = codenomad_client::bounded(8);
    let (mut reader2, lane2) = crate::chat::reader::Reader::fixture_open();
    reader2.install(false);

    backend.session = "ses-close-deferred-sync".into();
    rt.state.screen.launcher_mut().unwrap().project = Some(project);
    crate::workspace::opened(
        &mut rt.state,
        &crate::catalog::Project {
            id: "ws-close-sync".into(),
            path: "/repo/close-sync".into(),
            temporary: false,
        },
    );
    let _ = bound(&mut rt.state, &backend);
    rt.state.phase = crate::Phase::Ready;
    rt.state.commands = Some(cmd_tx2);
    rt.state.incoming = Some(ev_rx2);
    rt.state.reader = Some(reader2);
    rt.state.draft = rune::edit::TextEdit::new("confirmed via deferred reader sync");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt2) = cmd_rx2.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_id2 = prompt2.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt.state, &attempt_id2, PromptOutcome::Unconfirmed);
    capture(&mut rt.state);
    crate::chat::reader::invalidate(&mut rt.state);
    let gen2 = rt.state.reader.as_ref().unwrap().generation();

    lane2
        .events
        .try_send((
            gen2,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: vec![
                        crate::Message {
                            usage: None,
                            id: attempt_id2,
                            role: "user".into(),
                            completed: true,
                            body: "confirmed via deferred reader sync".into(),
                            parts: vec![],
                        }
                        .into(),
                    ],
                    older: None,
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    // Park the ReaderSync inside deferred_sync via the real deferred poll path.
    let _ = crate::chat::events::poll_chat_for_window(&mut rt.state, 8, true, 1.0);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    // Suspend drops deferred_sync; then SessionDeleted arrives and active tab closes.
    crate::chat::reader::suspend(&mut rt.state);
    ev_tx2.try_send(Event::SessionDeleted).unwrap();
    let active_key2 = {
        let ui = rt.state.workspace.as_ref().unwrap();
        ui.entries[ui.active].key.clone()
    };
    rt.update(|s, tx| crate::workspace::close(s, &active_key2, tx));

    let ui = rt.state.workspace.as_ref().unwrap();
    let resurrected_deferred_open = ui.entries.iter().any(|e| {
        matches!(&e.saved, Tab::Workspace(w) if w.drafts.values().any(|t| t == "confirmed via deferred reader sync"))
    });
    let resurrected_deferred_closed = ui.closed.iter().any(|w| {
        w.drafts
            .values()
            .any(|t| t == "confirmed via deferred reader sync")
    });
    assert!(
        !resurrected_deferred_open && !resurrected_deferred_closed,
        "closing active tab must settle confirmations from deferred_sync discarded during suspend"
    );
}

#[test]
fn stashed_resync_updates_restored_provenance_against_derived_edit() {
    let make_ws = |folder: &str, active: Option<&str>, drafts: &[(&str, &str)]| {
        crate::workspace::state::Workspace {
            backend_id: None,
            server_id: None,
            folder: folder.into(),
            project_name: None,
            temporary: true,
            occurrence: 1,
            workspace_id: None,
            active_session_id: active.map(str::to_owned),
            drafts: drafts
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        }
    };

    let mut ui = Ui::new();
    ui.fixture_ready();
    let closed_a = make_ws(
        "/tmp/prov-proj",
        Some("ses-del"),
        &[("ses-del", "restored A")],
    );
    let closed_b = make_ws(
        "/tmp/prov-proj",
        Some("ses-del"),
        &[("ses-del", "restored B")],
    );
    let closed_c = make_ws(
        "/tmp/prov-proj",
        Some("ses-del"),
        &[("ses-del", "restored C")],
    );
    let scope = crate::workspace::state::ProjectScope::from_workspace(&closed_a);
    // Push C, B, A so newest-first order is [A, B, C], all marked as restored archives.
    for ws in [&closed_c, &closed_b, &closed_a] {
        ui.closed.push(ws.clone());
        ui.closed_restored
            .push(std::collections::HashSet::from(["ses-del".into()]));
        ui.closed_derived_from.push(Default::default());
        ui.closed_unconfirmed_attempts.push(Default::default());
    }
    ui.closed_pending_deleted.push((scope, "ses-del".into()));

    let copy_a = DraftCopy::from_workspace(&closed_a, "ses-del").unwrap();
    let copy_b = DraftCopy::from_workspace(&closed_b, "ses-del").unwrap();

    // Tab 0 (stashed) projected A; Tabs 1 & 2 resynced to A & B while Tab 0 was stashed,
    // so Tab 2 currently carries restored provenance B; Tab 3 has an independent edit derived from B.
    let mut stashed_entry =
        crate::workspace::state::entry("tab-stashed".into(), Tab::Workspace(closed_a.clone()));
    stashed_entry.pending_drafts.insert("ses-del".into());
    stashed_entry
        .restored_drafts
        .insert("ses-del".into(), copy_a.clone());

    let mut open_1 =
        crate::workspace::state::entry("tab-1".into(), Tab::Workspace(closed_a.clone()));
    open_1.pending_drafts.insert("ses-del".into());
    open_1.restored_drafts.insert("ses-del".into(), copy_a);

    let mut open_2 =
        crate::workspace::state::entry("tab-2".into(), Tab::Workspace(closed_b.clone()));
    open_2.pending_drafts.insert("ses-del".into());
    open_2
        .restored_drafts
        .insert("ses-del".into(), copy_b.clone());

    let edited_b = make_ws(
        "/tmp/prov-proj",
        Some("ses-del"),
        &[("ses-del", "edited B")],
    );
    let mut open_3 = crate::workspace::state::entry("tab-3".into(), Tab::Workspace(edited_b));
    open_3.restored_drafts.remove("ses-del");
    open_3.derived_from.insert("ses-del".into(), copy_b);

    ui.entries = vec![open_1, open_2, open_3];
    ui.active = 0;

    let stashed = crate::workspace::state::StashedTemporary {
        tab_key: "tab-stashed".into(),
        original_index: 0,
        was_active: false,
        created_blank_key: None,
        project: crate::catalog::Project {
            id: "ws-prov".into(),
            path: "/tmp/prov-proj".into(),
            temporary: true,
        },
        backend: Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        folder: "/tmp/prov-proj".into(),
        backend_id: None,
        server_id: None,
        entry: stashed_entry,
        return_focus: None,
    };

    let snap = ui.snapshot_with_stashed(Some(&stashed));
    let mut persisted: Vec<&str> = snap
        .tabs
        .iter()
        .filter_map(|tab| match tab {
            Tab::Workspace(w) => w.drafts.get("ses-del").map(String::as_str),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .collect();
    persisted.sort_unstable();
    assert_eq!(
        persisted,
        vec!["edited B", "restored A", "restored C"],
        "snapshot_with_stashed must move restored provenance with redistributed bundles so derived-from-B suppresses B and preserves C"
    );
}
