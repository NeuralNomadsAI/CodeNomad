use super::super::recovery::recover_missing_session_draft_with_uuid;
use super::super::*;
use crate::workspace::NO_SESSION_DRAFT_ID;
use crate::workspace::state::{Backend, Tab};

#[test]
fn pure_unconfirmed_live_drafts_stay_bounded_to_max_drafts() {
    let mut s = crate::init();
    let mut ui = Ui::new();
    ui.fixture_ready();
    ui.entries[0].saved = Tab::Workspace(crate::workspace::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/repo".into(),
        project_name: None,
        temporary: false,
        occurrence: 0,
        workspace_id: Some("ws".into()),
        active_session_id: None,
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    });
    s.workspace = Some(ui);
    let mut b = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    b.workspace = "ws".into();
    // A session with an edited saved draft must never lose its draft when other sessions
    // accumulate unconfirmed locks.
    b.session = "kept-edited".into();
    let _ = bound(&mut s, &b);
    s.draft = rune::edit::TextEdit::new("edited user draft");
    s.composer
        .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(
            "msg_kept_edited".into(),
        ));
    capture(&mut s);

    // Sessions with unconfirmed locks preserve every lock up to MAX_DRAFTS (including those
    // with saved draft text) and then block leaving an additional unconfirmed session instead
    // of evicting earlier locks.
    for index in 0..(crate::workspace::MAX_DRAFTS - 1) {
        b.session = format!("ses-{index}");
        let _ = bound(&mut s, &b);
        s.draft = rune::edit::TextEdit::new("");
        s.composer
            .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(format!(
                "msg_{index}"
            )));
        assert!(!unconfirmed_drafts_full(&s));
        capture(&mut s);
    }
    b.session = "ses-overflow".into();
    let _ = bound(&mut s, &b);
    s.draft = rune::edit::TextEdit::new("draft with unconfirmed lock");
    s.composer
        .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(
            "msg_overflow".into(),
        ));
    assert!(unconfirmed_drafts_full(&s));
    // Every previously recorded unconfirmed session retains its anti-replay lock.
    b.session = "ses-0".into();
    let _ = bound(&mut s, &b);
    assert_eq!(s.composer.unconfirmed_id(), Some("msg_0"));
    b.session = "kept-edited".into();
    assert_eq!(bound(&mut s, &b), "edited user draft");
    assert_eq!(s.composer.unconfirmed_id(), Some("msg_kept_edited"));
}

#[test]
fn slash_unconfirmed_persists_across_tab_switch_and_recall_until_settled() {
    use crate::transport::{Command, PromptOutcome};
    let (sender, receiver) = codenomad_client::bounded(4);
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
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses-a".into();
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut s, &project);
    let _ = bound(&mut s, &backend);
    s.phase = crate::Phase::Ready;
    s.commands = Some(sender.clone());
    s.composer.picker.add_test_command("compact");
    let mut rt = rune::Runtime::new(s, crate::view, (800.0, 600.0), rune::Env::new(false, 1.0));
    rt.state.draft = rune::edit::TextEdit::new("/compact now");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Slash { attempt, .. } = receiver.try_recv().unwrap() else {
        panic!("expected slash command")
    };
    crate::composer::acknowledge(&mut rt.state, &attempt, PromptOutcome::Unconfirmed);
    assert_eq!(rt.state.draft.text.trim(), "/compact now");
    assert!(crate::composer::command_held(&rt.state));

    // Open a second tab, switch back to Tab 1, recall the command and confirm the hold remains.
    let first_tab = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| crate::workspace::new_tab(s, tx));
    let second_tab = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    assert_ne!(
        second_tab, first_tab,
        "new_tab must activate a distinct tab"
    );
    rt.update(|s, tx| crate::workspace::select(s, &first_tab, tx));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        first_tab,
        "select must return to the original tab"
    );
    rt.state.draft.clear();
    rt.update(|s, tx| assert!(crate::composer::recall::step(s, true, true, tx)));
    assert_eq!(rt.state.draft.text.trim(), "/compact now");
    assert!(crate::composer::command_held(&rt.state));
    assert!(!crate::composer::can_send(&rt.state));

    // An unrelated attempt receipt must not release the hold.
    crate::composer::acknowledge(
        &mut rt.state,
        "cmd_unrelated",
        PromptOutcome::Confirmed("cmd_unrelated".into()),
    );
    assert!(crate::composer::command_held(&rt.state));

    // Exact late receipt releases the hold.
    crate::composer::acknowledge(
        &mut rt.state,
        &attempt,
        PromptOutcome::Confirmed(attempt.clone()),
    );
    assert!(!crate::composer::command_held(&rt.state));
}

#[test]
fn failed_closed_recovery_reservation_is_atomic_and_preserves_pending_deleted() {
    let mut s = crate::init();
    s.show_launcher();
    let mut ui = Ui::new();
    ui.fixture_ready();
    let make_ws = |occ: u64, text: Option<&str>| crate::workspace::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/repo".into(),
        project_name: None,
        temporary: false,
        occurrence: occ,
        workspace_id: Some("ws".into()),
        active_session_id: None,
        drafts: text
            .map(|t| [("ses_fail_res".to_string(), t.to_string())].into())
            .unwrap_or_default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    ui.entries[0].saved = Tab::Workspace(make_ws(0, None));
    ui.closed = vec![
        make_ws(1, Some("closed first")),
        make_ws(2, Some("closed second")),
    ];
    ui.closed_restored = vec![Default::default(), Default::default()];
    ui.closed_derived_from = vec![Default::default(), Default::default()];
    s.workspace = Some(ui);

    // Failing UUID allocation on the second slot must move neither closed draft AND preserve
    // pending_deleted on the origin tab even though origin holds no draft under ses_fail_res.
    assert!(!recover_missing_session_draft_with_uuid(
        &mut s,
        Some(0),
        "ses_fail_res",
        || None,
    ));
    let ui = s.workspace.as_ref().unwrap();
    assert!(ui.entries[0].pending_deleted.contains("ses_fail_res"));
    assert_eq!(
        ui.closed[0].drafts.get("ses_fail_res").map(String::as_str),
        Some("closed first")
    );
    assert_eq!(
        ui.closed[1].drafts.get("ses_fail_res").map(String::as_str),
        Some("closed second")
    );
    let Tab::Workspace(origin) = &ui.entries[0].saved else {
        panic!("expected workspace");
    };
    assert!(origin.drafts.is_empty());

    // Subsequent retry with working UUID recovers BOTH closed drafts and clears pending_deleted.
    assert!(poll_pending_deleted(&mut s));
    let ui = s.workspace.as_ref().unwrap();
    assert!(!ui.entries[0].pending_deleted.contains("ses_fail_res"));
    let Tab::Workspace(origin) = &ui.entries[0].saved else {
        panic!("expected workspace");
    };
    assert_eq!(
        origin.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("closed second")
    );
    assert!(origin.drafts.values().any(|v| v == "closed first"));

    // Restored copy X in ui.closed + open sibling holding Copy(X) clear
    // authority + two independent closed drafts. Failed UUID reservation must preserve the
    // open sibling's clear authority so retry recovers the two independent drafts without
    // resurrecting X.
    let mut s2 = crate::init();
    s2.show_launcher();
    let mut ui2 = Ui::new();
    ui2.fixture_ready();
    let make_ws2 = |occ: u64, text: Option<&str>| crate::workspace::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/repo".into(),
        project_name: None,
        temporary: false,
        occurrence: occ,
        workspace_id: Some("ws".into()),
        active_session_id: None,
        drafts: text
            .map(|t| [("ses_r11_auth".to_string(), t.to_string())].into())
            .unwrap_or_default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let copy_x = DraftCopy::from_parts(Some("cleared X".into()), false, None).unwrap();
    ui2.entries[0].saved = Tab::Workspace(make_ws2(0, None));
    ui2.entries[0].cleared.insert("ses_r11_auth".into());
    ui2.entries[0]
        .clear_authority
        .insert("ses_r11_auth".into(), ClearAuthority::Copy(copy_x));
    ui2.closed = vec![
        make_ws2(1, Some("cleared X")),
        make_ws2(2, Some("indep 1")),
        make_ws2(3, Some("indep 2")),
    ];
    ui2.closed_restored = vec![
        ["ses_r11_auth".to_string()].into(),
        Default::default(),
        Default::default(),
    ];
    ui2.closed_derived_from = vec![Default::default(), Default::default(), Default::default()];
    s2.workspace = Some(ui2);
    assert!(!recover_missing_session_draft_with_uuid(
        &mut s2,
        Some(0),
        "ses_r11_auth",
        || None,
    ));
    assert!(
        s2.workspace.as_ref().unwrap().entries[0]
            .clear_authority
            .contains_key("ses_r11_auth"),
        "failed reservation must preserve open clear_authority for retry"
    );
    assert!(poll_pending_deleted(&mut s2));
    let Tab::Workspace(after2) = &s2.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace");
    };
    assert!(after2.drafts.values().any(|v| v == "indep 1"));
    assert!(after2.drafts.values().any(|v| v == "indep 2"));
    assert!(
        !after2.drafts.values().any(|v| v == "cleared X"),
        "retry must not resurrect X cleared by open sibling"
    );

    // SSE deletion arrives while Tab 0 displays the deleted session in active
    // chat and Tab 1 (same project) is eligible on launcher. If UUID reservation fails once,
    // project-level retry lets Tab 1 recover the closed drafts on the next poll even while
    // Tab 0 remains in active chat.
    let mut s3 = crate::init();
    s3.show_chat();
    let mut ui3 = Ui::new();
    ui3.fixture_ready();
    let make_ws3 =
        |occ: u64, active_id: Option<&str>, text: Option<&str>| crate::workspace::Workspace {
            backend_id: None,
            server_id: None,
            folder: "/repo".into(),
            project_name: None,
            temporary: false,
            occurrence: occ,
            workspace_id: Some("ws".into()),
            active_session_id: active_id.map(str::to_owned),
            drafts: text
                .map(|t| [("ses_r12_act".to_string(), t.to_string())].into())
                .unwrap_or_default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: Default::default(),
        };
    ui3.entries[0].saved = Tab::Workspace(make_ws3(0, Some("ses_r12_act"), Some("open active")));
    ui3.entries.push(crate::workspace::state::entry(
        "tab-1".into(),
        Tab::Workspace(make_ws3(1, None, None)),
    ));
    ui3.active = 0;
    ui3.closed = vec![
        make_ws3(2, None, Some("closed one")),
        make_ws3(3, None, Some("closed two")),
    ];
    ui3.closed_restored = vec![Default::default(), Default::default()];
    ui3.closed_derived_from = vec![Default::default(), Default::default()];
    s3.workspace = Some(ui3);
    assert!(!recover_missing_session_draft_with_uuid(
        &mut s3,
        Some(0),
        "ses_r12_act",
        || None,
    ));
    assert!(
        !s3.workspace
            .as_ref()
            .unwrap()
            .closed_pending_deleted
            .is_empty(),
        "failed reservation while origin is in active chat must arm project-level retry"
    );
    // Tab 0 is STILL in active chat, yet Tab 1 is eligible and recovers both closed drafts.
    assert!(poll_pending_deleted(&mut s3));
    let ui3 = s3.workspace.as_ref().unwrap();
    assert!(ui3.closed_pending_deleted.is_empty());
    assert!(ui3.entries[0].pending_deleted.contains("ses_r12_act"));
    let Tab::Workspace(tab1) = &ui3.entries[1].saved else {
        panic!("expected workspace tab 1");
    };
    assert!(tab1.drafts.values().any(|v| v == "closed one"));
    assert!(tab1.drafts.values().any(|v| v == "closed two"));

    // UUID reservation fails while Tab 0 is in active chat and NO sibling tab
    // exists yet; when a sibling tab opens later, `poll_pending_deleted` recovers the closed
    // drafts onto the new sibling while Tab 0 stays in active chat.
    let mut s4 = crate::init();
    s4.show_chat();
    let mut ui4 = Ui::new();
    ui4.fixture_ready();
    ui4.entries[0].saved = Tab::Workspace(make_ws3(0, Some("ses_r12_act"), Some("open active 4")));
    ui4.active = 0;
    ui4.closed = vec![
        make_ws3(1, None, Some("late closed one")),
        make_ws3(2, None, Some("late closed two")),
    ];
    ui4.closed_restored = vec![Default::default(), Default::default()];
    ui4.closed_derived_from = vec![Default::default(), Default::default()];
    s4.workspace = Some(ui4);
    assert!(!recover_missing_session_draft_with_uuid(
        &mut s4,
        Some(0),
        "ses_r12_act",
        || None,
    ));
    // No eligible tab yet -> poll stays quiet and keeps retry armed.
    assert!(!poll_pending_deleted(&mut s4));
    // A sibling tab for the same project arrives later (e.g. via `opened`).
    let ui4 = s4.workspace.as_mut().unwrap();
    ui4.entries.push(crate::workspace::state::entry(
        "tab-1".into(),
        Tab::Workspace(make_ws3(3, None, None)),
    ));
    assert!(poll_pending_deleted(&mut s4));
    let ui4 = s4.workspace.as_ref().unwrap();
    assert!(ui4.closed_pending_deleted.is_empty());
    assert!(ui4.entries[0].pending_deleted.contains("ses_r12_act"));
    let Tab::Workspace(late_tab1) = &ui4.entries[1].saved else {
        panic!("expected workspace tab 1");
    };
    assert!(late_tab1.drafts.values().any(|v| v == "late closed one"));
    assert!(late_tab1.drafts.values().any(|v| v == "late closed two"));
}

#[test]
fn late_confirmation_clears_only_owning_closed_tab_and_syncs_reopened_projection() {
    use crate::transport::{Command, PromptOutcome};
    let (sender, receiver) = codenomad_client::bounded(4);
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
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses-shared".into();

    let mut rt = rune::Runtime::new(s, crate::view, (800.0, 600.0), rune::Env::new(false, 1.0));
    // Open BOTH Tab B and Tab A concurrently so each authors "same text" independently
    // (neither inherits the other's closed draft).
    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    let _ = bound(&mut rt.state, &backend);
    rt.state.draft = rune::edit::TextEdit::new("same text");
    capture(&mut rt.state);
    let tab_b = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    // Tab A opens while Tab B is still open, binds ses-shared independently, and authors "same text".
    rt.update(crate::workspace::new_tab);
    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    let _ = bound(&mut rt.state, &backend);
    rt.state.phase = crate::Phase::Ready;
    rt.state.commands = Some(sender.clone());
    rt.state.draft = rune::edit::TextEdit::new("same text");
    capture(&mut rt.state);
    let tab_a = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    // Close Tab B first (independent closed draft with no unconfirmed attempt).
    rt.update(|s, tx| crate::workspace::close(s, &tab_b, tx));

    // Tab A now sends its own "same text", receives Unconfirmed, and closes.
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_id = prompt.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt.state, &attempt_id, PromptOutcome::Unconfirmed);
    capture(&mut rt.state);
    rt.update(crate::workspace::new_tab);
    rt.update(|s, tx| crate::workspace::close(s, &tab_a, tx));

    // Tab C: reopened on the same project with a pending closed projection, not bound to ses-shared.
    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    let saved_scope = match &rt.state.workspace.as_ref().unwrap().entries
        [rt.state.workspace.as_ref().unwrap().active]
        .saved
    {
        Tab::Workspace(w) => w.clone(),
        _ => panic!("expected workspace tab C"),
    };

    // Late confirmation arrives: must erase ONLY Tab A's closed copy (index 1), keep Tab B's
    // independent closed copy (index 0) intact, and bump revision.
    let rev_before = rt.state.workspace.as_ref().unwrap().revision;
    let mut ui = rt.state.workspace.take().unwrap();
    assert_eq!(ui.closed.len(), 2);
    assert!(ui.closed_unconfirmed_attempts[0].is_empty());
    assert_eq!(
        ui.closed_unconfirmed_attempts[1]
            .get("ses-shared")
            .map(String::as_str),
        Some(attempt_id.as_str())
    );
    confirm_unconfirmed_for(
        &mut rt.state,
        &mut ui,
        &saved_scope,
        "ses-shared",
        &attempt_id,
    );
    assert!(
        ui.revision > rev_before,
        "clearing a closed unconfirmed draft must mark workspace dirty"
    );
    assert_eq!(
        ui.closed[0].drafts.get("ses-shared").map(String::as_str),
        Some("same text"),
        "independent closed Tab B draft (index 0) must survive Tab A's late confirmation"
    );
    assert_eq!(
        ui.closed[1].drafts.get("ses-shared"),
        None,
        "owning closed Tab A draft (index 1) must be cleared by Tab A's late confirmation"
    );
    rt.state.workspace = Some(ui);

    // Reverse close order (Blocker #1): Tab A closes FIRST with unconfirmed "same text",
    // then Tab B closes SECOND with independent "same text". Tab C opens and binds ses-shared
    // (receiving Tab B's newer draft). Late confirmation of Tab A must release Tab C's lock
    // WITHOUT erasing Tab B's draft in Tab C, while erasing Tab A's closed copy.
    let mut s_rev = crate::init();
    crate::gallery::shell::fixture(&mut s_rev);
    let mut ui_rev = Ui::new();
    ui_rev.fixture_ready();
    s_rev.workspace = Some(ui_rev);
    let mut rt_rev = rune::Runtime::new(
        s_rev,
        crate::view,
        (800.0, 600.0),
        rune::Env::new(false, 1.0),
    );
    rt_rev.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt_rev.state, &project);
    let _ = bound(&mut rt_rev.state, &backend);
    rt_rev.state.phase = crate::Phase::Ready;
    rt_rev.state.commands = Some(sender.clone());
    rt_rev.state.draft = rune::edit::TextEdit::new("same text");
    rt_rev.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt_rev) = receiver.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_rev = prompt_rev.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt_rev.state, &attempt_rev, PromptOutcome::Unconfirmed);
    capture(&mut rt_rev.state);
    let tab_a_rev = rt_rev
        .state
        .workspace
        .as_ref()
        .unwrap()
        .active_key()
        .to_owned();

    // Tab B opens while Tab A is open, binds ses-shared independently, and authors "same text".
    rt_rev.update(crate::workspace::new_tab);
    rt_rev.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt_rev.state, &project);
    let _ = bound(&mut rt_rev.state, &backend);
    rt_rev.state.draft = rune::edit::TextEdit::new("same text");
    capture(&mut rt_rev.state);
    let tab_b_rev = rt_rev
        .state
        .workspace
        .as_ref()
        .unwrap()
        .active_key()
        .to_owned();

    // Close Tab A FIRST (ui.closed[0]), then Tab B SECOND (ui.closed[1]).
    rt_rev.update(|s, tx| crate::workspace::close(s, &tab_a_rev, tx));
    rt_rev.update(crate::workspace::new_tab);
    rt_rev.update(|s, tx| crate::workspace::close(s, &tab_b_rev, tx));

    // Tab C opens and binds ses-shared -> receives Tab B's independent draft + anti-replay lock.
    rt_rev.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt_rev.state, &project);
    let delivered_text = bound(&mut rt_rev.state, &backend);
    assert_eq!(delivered_text, "same text");
    rt_rev.state.draft = rune::edit::TextEdit::new(delivered_text);
    assert_eq!(
        rt_rev.state.composer.unconfirmed_id(),
        Some(attempt_rev.as_str()),
        "Tab C must still carry the anti-replay lock until Tab A's attempt settles"
    );
    // Tab A's attempt confirms: Tab C's lock clears, Tab B's draft survives in Tab C,
    // and Tab A's closed copy in ui.closed[0] is cleared.
    confirm_unconfirmed(&mut rt_rev.state, &attempt_rev);
    assert_eq!(rt_rev.state.composer.unconfirmed_id(), None);
    assert_eq!(
        rt_rev.state.draft.text, "same text",
        "late confirmation of Tab A must not erase Tab B's delivered independent draft"
    );
    let ui_rev = rt_rev.state.workspace.as_ref().unwrap();
    assert_eq!(
        ui_rev.closed[0].drafts.get("ses-shared"),
        None,
        "Tab A's closed copy must still be cleared on confirmation"
    );

    // Now test when ONLY Tab A was in ui.closed (no independent Tab B): clearing the closed
    // copy must also clear Tab C's pending closed projection so restart cannot resurrect it.
    let mut s2 = crate::init();
    crate::gallery::shell::fixture(&mut s2);
    let mut ui2 = Ui::new();
    ui2.fixture_ready();
    s2.workspace = Some(ui2);
    let mut rt2 = rune::Runtime::new(s2, crate::view, (800.0, 600.0), rune::Env::new(false, 1.0));
    rt2.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt2.state, &project);
    let _ = bound(&mut rt2.state, &backend);
    rt2.state.phase = crate::Phase::Ready;
    rt2.state.commands = Some(sender);
    rt2.state.draft = rune::edit::TextEdit::new("only sent once");
    rt2.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt2) = receiver.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_id2 = prompt2.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt2.state, &attempt_id2, PromptOutcome::Unconfirmed);
    capture(&mut rt2.state);
    let tab_a2 = rt2
        .state
        .workspace
        .as_ref()
        .unwrap()
        .active_key()
        .to_owned();
    rt2.update(crate::workspace::new_tab);
    rt2.update(|s, tx| crate::workspace::close(s, &tab_a2, tx));
    rt2.state.screen.launcher_mut().unwrap().project = Some(project);
    crate::workspace::opened(
        &mut rt2.state,
        &crate::catalog::Project {
            id: "ws".into(),
            path: "/repo".into(),
            temporary: false,
        },
    );
    let saved_scope2 = match &rt2.state.workspace.as_ref().unwrap().entries
        [rt2.state.workspace.as_ref().unwrap().active]
        .saved
    {
        Tab::Workspace(w) => {
            assert_eq!(
                w.drafts.get("ses-shared").map(String::as_str),
                Some("only sent once"),
                "reopened tab should project closed draft before confirmation"
            );
            w.clone()
        }
        _ => panic!("expected workspace tab"),
    };
    let mut ui2 = rt2.state.workspace.take().unwrap();
    confirm_unconfirmed_for(
        &mut rt2.state,
        &mut ui2,
        &saved_scope2,
        "ses-shared",
        &attempt_id2,
    );
    let Tab::Workspace(tab_c2) = &ui2.entries[ui2.active].saved else {
        panic!("expected workspace tab");
    };
    assert!(
        !tab_c2.drafts.contains_key("ses-shared"),
        "late confirmation clearing only a closed copy must resync reopened projections"
    );
}

#[test]
fn deleted_session_recovery_releases_closed_unconfirmed_locks() {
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
    backend.session = "ses-active".into();
    let _ = bound(&mut s, &backend);
    let saved_ws = match &s.workspace.as_ref().unwrap().entries[0].saved {
        Tab::Workspace(w) => w.clone(),
        _ => panic!("expected workspace"),
    };
    {
        let ui = s.workspace.as_mut().unwrap();
        for index in 0..crate::workspace::state::MAX_UNCONFIRMED_LOCKS {
            ui.remember_closed_unconfirmed(
                &saved_ws,
                format!("ses-dead-{index}"),
                crate::composer::UnconfirmedPrompt::locked(format!("msg_dead_{index}")),
            );
        }
        assert_eq!(
            ui.closed_unconfirmed_count(),
            crate::workspace::state::MAX_UNCONFIRMED_LOCKS
        );
    }
    s.composer
        .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(
            "msg_active".into(),
        ));
    assert!(unconfirmed_drafts_full(&s));
    recover_missing_session_draft(&mut s, "ses-dead-0");
    assert_eq!(
        s.workspace.as_ref().unwrap().closed_unconfirmed_count(),
        crate::workspace::state::MAX_UNCONFIRMED_LOCKS - 1
    );
    assert!(
        !unconfirmed_drafts_full(&s),
        "recovering a deleted session must free its orphaned closed_unconfirmed lock"
    );

    // Medium #3: when NO tab of the project is open and there is NO closed draft left,
    // draining a deleted-session hook must STILL release its closed_unconfirmed lock.
    let hook_no_tab = session_deleted_hook(&s, "ses-dead-1").expect("hook");
    {
        let ui = s.workspace.as_mut().unwrap();
        ui.entries.clear();
        ui.entries.push(crate::workspace::state::entry(
            "tab-blank".into(),
            Tab::Blank,
        ));
        ui.active = 0;
        ui.closed.clear();
        ui.closed_restored.clear();
        ui.closed_derived_from.clear();
        ui.closed_unconfirmed_attempts.clear();
    }
    hook_no_tab();
    let before_count = s.workspace.as_ref().unwrap().closed_unconfirmed_count();
    let _ = drain_window_deleted_sessions(&mut s);
    assert_eq!(
        s.workspace.as_ref().unwrap().closed_unconfirmed_count(),
        before_count - 1,
        "deleted session arriving with no open project tabs must still release its closed_unconfirmed lock"
    );
}

#[test]
fn closing_active_tab_drains_queued_confirmation_before_session_deleted_recovery() {
    use crate::transport::{Command, Event, PromptOutcome};
    let (cmd_tx, cmd_rx) = codenomad_client::bounded(4);
    let (ev_tx, ev_rx) = codenomad_client::bounded(8);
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
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses-confirm-close".into();
    let mut rt = rune::Runtime::new(s, crate::view, (800.0, 600.0), rune::Env::new(false, 1.0));
    // Keep a sibling tab open on the same project so any recovered draft would land there.
    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    rt.update(crate::workspace::new_tab);
    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    let _ = bound(&mut rt.state, &backend);
    rt.state.phase = crate::Phase::Ready;
    rt.state.commands = Some(cmd_tx.clone());
    rt.state.incoming = Some(ev_rx);
    rt.state.draft = rune::edit::TextEdit::new("already sent");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_id = prompt.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt.state, &attempt_id, PromptOutcome::Unconfirmed);
    capture(&mut rt.state);

    // Queue the late confirmation in incoming AND trigger the ingress session.deleted hook
    // before closing the active tab.
    ev_tx
        .try_send(Event::InboxDelta(
            codenomad_client::inbox::InboxDelta::Removed(attempt_id),
        ))
        .unwrap();
    let hook = session_deleted_hook(&rt.state, &backend.session).expect("hook");
    hook();
    let active_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| crate::workspace::close(s, &active_key, tx));

    let ui = rt.state.workspace.as_ref().unwrap();
    let any_resurrected = ui
        .entries
        .iter()
        .filter_map(|e| match &e.saved {
            Tab::Workspace(w) => Some(w),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .chain(ui.closed.iter())
        .any(|w| w.drafts.values().any(|text| text == "already sent"));
    assert!(
        !any_resurrected,
        "queued confirmation on active tab must clear prompt before session.deleted recovery"
    );

    // Medium #4: same scenario when closing an INACTIVE cached tab with queued confirmation
    // and session.deleted already buffered.
    let (ev_tx2, ev_rx2) = codenomad_client::bounded(8);
    backend.session = "ses-confirm-close-inactive".into();
    rt.update(crate::workspace::new_tab);
    rt.state.screen.launcher_mut().unwrap().project = Some(project.clone());
    crate::workspace::opened(&mut rt.state, &project);
    let _ = bound(&mut rt.state, &backend);
    rt.state.phase = crate::Phase::Ready;
    rt.state.commands = Some(cmd_tx);
    rt.state.incoming = Some(ev_rx2);
    rt.state.draft = rune::edit::TextEdit::new("already sent inactive");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(prompt2) = cmd_rx.try_recv().unwrap() else {
        panic!("expected prompt command")
    };
    let attempt_id2 = prompt2.id.expect("prompt id");
    crate::composer::acknowledge(&mut rt.state, &attempt_id2, PromptOutcome::Unconfirmed);
    capture(&mut rt.state);
    let inactive_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    let hook2 = session_deleted_hook(&rt.state, &backend.session).expect("hook");
    // Switch away so the tab becomes an inactive cached tab.
    rt.update(crate::workspace::new_tab);
    // Queue late confirmation + SessionDeleted into the inactive tab's incoming channel and
    // fire the ingress hook before closing that inactive tab.
    ev_tx2
        .try_send(Event::InboxDelta(
            codenomad_client::inbox::InboxDelta::Removed(attempt_id2),
        ))
        .unwrap();
    ev_tx2.try_send(Event::SessionDeleted).unwrap();
    hook2();
    rt.update(|s, tx| crate::workspace::close(s, &inactive_key, tx));

    let ui = rt.state.workspace.as_ref().unwrap();
    let any_inactive_resurrected = ui
        .entries
        .iter()
        .filter_map(|e| match &e.saved {
            Tab::Workspace(w) => Some(w),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .chain(ui.closed.iter())
        .any(|w| {
            w.drafts
                .values()
                .any(|text| text == "already sent inactive")
        });
    assert!(
        !any_inactive_resurrected,
        "queued confirmation on inactive cached tab must clear prompt before session.deleted recovery"
    );
}
