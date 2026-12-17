use super::super::entry;
use super::*;
use crate::{Screen, init, launcher::Launcher};
use rune::{Env, Runtime};

#[test]
fn detach_stopped_temporary_keeps_drafts_when_retained_and_purges_when_deleted() {
    let mut s = init();
    s.screen = Screen::Launcher(Box::new(Launcher::fixture()));
    let mut ui = Ui::new();
    ui.fixture_ready();
    let project_retained = Project {
        id: "ws-retained".into(),
        path: "/tmp/cn-ret".into(),
        temporary: true,
    };
    let project_deleted = Project {
        id: "ws-deleted".into(),
        path: "/tmp/cn-del".into(),
        temporary: true,
    };
    let mut w_ret = crate::workspace::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/tmp/cn-ret".into(),
        project_name: None,
        temporary: true,
        occurrence: 1,
        workspace_id: Some("ws-retained".into()),
        active_session_id: None,
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    w_ret.drafts.insert("s-1".into(), "keep me".into());
    let mut e_ret = entry("tab-0".into(), Tab::Workspace(w_ret));
    e_ret.project = Some(project_retained);

    let mut w_del = crate::workspace::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/tmp/cn-del".into(),
        project_name: None,
        temporary: true,
        occurrence: 1,
        workspace_id: Some("ws-deleted".into()),
        active_session_id: None,
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    w_del.drafts.insert("s-2".into(), "drop me".into());
    let mut e_del = entry("tab-1".into(), Tab::Workspace(w_del));
    e_del.project = Some(project_deleted);

    ui.entries = vec![e_ret, e_del];
    ui.active = 0;
    s.workspace = Some(ui);
    let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(detach_stopped_temporary(s, "ws-retained", true, true, tx));
        assert!(detach_stopped_temporary(s, "ws-deleted", true, false, tx));
    });
    let closed = &rt.state.workspace.as_ref().unwrap().closed;
    assert!(
        closed.iter().any(|w| w.folder == "/tmp/cn-ret"
            && w.drafts.get("s-1").map(String::as_str) == Some("keep me")),
        "retained workspace.stopped must preserve drafts in ui.closed"
    );
    assert!(
        closed.iter().all(|w| w.folder != "/tmp/cn-del"),
        "deleted non-retained workspace.stopped must purge drafts"
    );
}

#[test]
fn retained_stopped_preserves_oversized_live_draft_and_late_deleted_stop_detaches_after_registry() {
    let mut s = init();
    let mut l = Launcher::fixture();
    l.server_id = Some("srv-test".into());
    s.screen = Screen::Launcher(Box::new(l));
    let mut ui = Ui::new();
    ui.fixture_ready();

    // Tab 0: oversized in-memory live_draft -> retained stop must keep tab open!
    let w_big = crate::workspace::Workspace {
        backend_id: Some("external".into()),
        server_id: Some("srv-test".into()),
        folder: "/tmp/cn-big".into(),
        project_name: None,
        temporary: true,
        occurrence: 1,
        workspace_id: Some("ws-big".into()),
        active_session_id: Some("s-big".into()),
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let mut e_big = entry("tab-0".into(), Tab::Workspace(w_big));
    e_big.project = Some(Project {
        id: "ws-big".into(),
        path: "/tmp/cn-big".into(),
        temporary: true,
    });
    e_big.live_drafts.insert(
        "s-big".into(),
        LiveDraft::fixture_oversized("x".repeat(70_000)),
    );

    // Tab 1: unmarked by an earlier temporaryChanged poll, then receives late deleted stop!
    let w_late = crate::workspace::Workspace {
        backend_id: Some("external".into()),
        server_id: Some("srv-test".into()),
        folder: "/tmp/cn-late".into(),
        project_name: None,
        temporary: true,
        occurrence: 1,
        workspace_id: Some("ws-late".into()),
        active_session_id: None,
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let mut e_late = entry("tab-1".into(), Tab::Workspace(w_late));
    e_late.project = Some(Project {
        id: "ws-late".into(),
        path: "/tmp/cn-late".into(),
        temporary: true,
    });

    // Tab 2: device attachment in live_drafts -> retained stop must also keep tab open!
    let w_dev = crate::workspace::Workspace {
        backend_id: Some("external".into()),
        server_id: Some("srv-test".into()),
        folder: "/tmp/cn-dev".into(),
        project_name: None,
        temporary: true,
        occurrence: 1,
        workspace_id: Some("ws-dev".into()),
        active_session_id: Some("s-dev".into()),
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let mut e_dev = entry("tab-2".into(), Tab::Workspace(w_dev));
    e_dev.project = Some(Project {
        id: "ws-dev".into(),
        path: "/tmp/cn-dev".into(),
        temporary: true,
    });
    e_dev.live_drafts.insert(
        "s-dev".into(),
        LiveDraft::fixture_device_attachment("photo.png", b"png-bytes"),
    );

    ui.entries = vec![e_big, e_late, e_dev];
    ui.active = 0;
    s.workspace = Some(ui);
    let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        // 1. Retained stop on tabs with oversized live_draft or device attachments keeps them open
        assert!(!detach_stopped_temporary(s, "ws-big", true, true, tx));
        assert!(!detach_stopped_temporary(s, "ws-dev", true, true, tx));
        assert_eq!(s.workspace.as_ref().unwrap().entries.len(), 3);

        // 2. Registry update arrives BEFORE workspace.stopped in an earlier poll
        assert!(reconcile_temporary_folders(
            s,
            &["/tmp/cn-big".into(), "/tmp/cn-dev".into()]
        ));
        // Late deleted non-retained stop still detaches tab-1 cleanly!
        assert!(detach_stopped_temporary(s, "ws-late", true, false, tx));
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().entries.len(), 2);
    assert_eq!(rt.state.workspace.as_ref().unwrap().entries[0].key, "tab-0");
    assert_eq!(rt.state.workspace.as_ref().unwrap().entries[1].key, "tab-2");
}

#[test]
fn restore_stashed_leaves_unopened_neighbour_uncached_and_preserves_unrelated_pending_job() {
    let mut s = init();
    let mut l = Launcher::fixture();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let temp_project = Project {
        id: "ws-yield".into(),
        path: "/tmp/cn-yield".into(),
        temporary: true,
    };
    l.connection = Some(backend.clone());
    l.server_id = Some("srv-neigh".into());
    l.project = Some(temp_project.clone());
    s.screen = Screen::Launcher(Box::new(l));
    let mut ui = Ui::new();
    ui.fixture_ready();

    // tab-0: restored-but-unopened neighbour (project: None, binding: None, cache: None)
    let w_neigh = crate::workspace::Workspace {
        backend_id: Some("external".into()),
        server_id: Some("srv-neigh".into()),
        folder: "/repo/unopened".into(),
        project_name: None,
        temporary: false,
        occurrence: 1,
        workspace_id: None,
        active_session_id: None,
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let e_neigh = entry("tab-0".into(), Tab::Workspace(w_neigh));

    // tab-1: active opened temporary workspace
    let w_temp = crate::workspace::Workspace {
        backend_id: Some("external".into()),
        server_id: Some("srv-neigh".into()),
        folder: "/tmp/cn-yield".into(),
        project_name: None,
        temporary: true,
        occurrence: 1,
        workspace_id: Some("ws-yield".into()),
        active_session_id: None,
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let mut e_temp = entry("tab-1".into(), Tab::Workspace(w_temp));
    e_temp.binding = Some(backend);
    e_temp.project = Some(Project {
        id: "ws-yield".into(),
        path: "/tmp/cn-yield".into(),
        temporary: true,
    });

    ui.entries = vec![e_neigh, e_temp];
    ui.active = 1;
    s.workspace = Some(ui);
    let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        let stashed = stash_for_discard(s, "tab-1", Some("t-tab-1".into()), tx)
            .expect("stash active temporary tab");
        // Yielding to unopened neighbour tab-0 started launcher::restore tagged with "tab-0"
        assert_eq!(
            s.screen
                .launcher()
                .and_then(|l| l.pending_restore_intent.as_deref()),
            Some("tab-0")
        );
        assert!(s.screen.launcher().is_some_and(|l| l.pending));
        restore_stashed(s, stashed, true, tx);
        assert!(
            s.screen.launcher().is_some_and(|l| !l.pending),
            "restore_stashed must cancel neighbour restore"
        );
        assert!(
            s.workspace.as_ref().unwrap().entries[0].cache.is_none(),
            "unopened neighbour must not receive an empty cache so later clicks still restore it"
        );

        // Now verify an unrelated pending job on an opened neighbour (e.g. CreateSession,
        // pending_restore_intent == None) keeps the neighbour active so its Reply::Created
        // binds to the neighbour rather than the restored temporary tab!
        let neigh_project = Project {
            id: "ws-neigh-open".into(),
            path: "/repo/unopened".into(),
            temporary: false,
        };
        s.workspace.as_mut().unwrap().entries[0].project = Some(neigh_project.clone());
        let stashed2 = stash_for_discard(s, "tab-1", Some("t-tab-1".into()), tx)
            .expect("stash active temporary tab again");
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(neigh_project.clone());
            l.pending = true;
            l.pending_restore_intent = None;
        }
        restore_stashed(s, stashed2, true, tx);
        assert!(
            s.screen.launcher().is_some_and(|l| l.pending),
            "unrelated non-restore pending job must not be cancelled by restore_stashed"
        );
        assert_eq!(
            s.workspace.as_ref().unwrap().active_key(),
            "tab-0",
            "neighbour tab with in-flight job must remain active until its job settles"
        );
        assert_eq!(
            s.screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .map(|p| p.id.as_str()),
            Some("ws-neigh-open"),
            "active launcher project must remain the neighbour owning the pending job"
        );
        assert_eq!(
            s.workspace.as_ref().unwrap().entries.len(),
            2,
            "stashed temporary tab must still be restored into the tab strip"
        );
    });
}

#[test]
fn finish_discarded_keeps_parallel_provenance_aligned_respects_clear_authority_and_purges_locks() {
    let mut s = init();
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let temp_project = Project {
        id: "ws-temp".into(),
        path: "/tmp/cn-temp".into(),
        temporary: true,
    };
    let mut l = Launcher::fixture();
    l.connection = Some(backend.clone());
    l.server_id = Some("srv-test".into());
    l.project = Some(temp_project.clone());
    s.screen = Screen::Launcher(Box::new(l));
    let mut ui = Ui::new();
    ui.fixture_ready();
    let mut temp_ws = crate::workspace::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/tmp/cn-temp".into(),
        project_name: None,
        temporary: true,
        occurrence: 1,
        workspace_id: Some("ws-temp".into()),
        active_session_id: Some("ses-temp".into()),
        drafts: std::collections::BTreeMap::from([("ses-temp".into(), "temp draft".into())]),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let mut temp_entry = entry("tab-temp".into(), Tab::Workspace(temp_ws.clone()));
    temp_entry.project = Some(temp_project.clone());
    temp_entry.binding = Some(backend.clone());

    // Seed ui.closed with [temp_ws, other_a (unconfirmed "same"), other_b (independent "same")].
    let other_a = crate::workspace::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/repo/other".into(),
        project_name: None,
        temporary: false,
        occurrence: 1,
        workspace_id: Some("ws-other".into()),
        active_session_id: Some("ses-other".into()),
        drafts: std::collections::BTreeMap::from([("ses-other".into(), "same".into())]),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let mut other_b = other_a.clone();
    other_b.occurrence = 2;

    let derived_a = super::super::drafts::DraftCopy::from_workspace(&other_a, "ses-other")
        .expect("derived copy a");
    let mut derived_b_ws = other_b.clone();
    derived_b_ws
        .drafts
        .insert("ses-other".into(), "origin-b".into());
    let derived_b = super::super::drafts::DraftCopy::from_workspace(&derived_b_ws, "ses-other")
        .expect("derived copy b");
    ui.closed = vec![temp_ws.clone(), other_a.clone(), other_b.clone()];
    ui.closed_restored = vec![
        std::collections::HashSet::from(["ses-temp".into()]),
        std::collections::HashSet::from(["ses-restored-a".into()]),
        std::collections::HashSet::from(["ses-restored-b".into()]),
    ];
    ui.closed_derived_from = vec![
        Default::default(),
        std::collections::BTreeMap::from([("ses-other".into(), derived_a.clone())]),
        std::collections::BTreeMap::from([("ses-other".into(), derived_b.clone())]),
    ];
    ui.closed_unconfirmed_attempts = vec![
        Default::default(),
        std::collections::BTreeMap::from([("ses-other".into(), "att-a".into())]),
        Default::default(),
    ];
    ui.remember_closed_unconfirmed(
        &temp_ws,
        "ses-temp".into(),
        crate::composer::UnconfirmedPrompt::locked("att-temp".into()),
    );
    // Also seed an edited/cleared unconfirmed lock from an earlier session on the same
    // temporary workspace (absent from closed_unconfirmed_attempts and active_session_id).
    ui.remember_closed_unconfirmed(
        &temp_ws,
        "ses-temp-edited".into(),
        crate::composer::UnconfirmedPrompt::locked("att-temp-edited".into()),
    );
    ui.remember_closed_unconfirmed(
        &other_a,
        "ses-other".into(),
        crate::composer::UnconfirmedPrompt::fixture_unedited_text("att-a".into(), "same"),
    );
    ui.entries = vec![entry("tab-0".into(), Tab::Blank), temp_entry];
    ui.active = 1;
    s.workspace = Some(ui);
    let preview_session = "ses-background";
    s.preview
        .owners
        .request(preview_session, "main", "tab-temp", None);
    s.preview
        .shown
        .insert(("tab-temp".into(), preview_session.into()));
    s.preview.sessions.insert(
        preview_session.into(),
        crate::preview::SessionPreview::new("http://localhost:3000/".into(), false),
    );

    let mut rt = Runtime::new(s, crate::view, (800.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        let stashed = stash_for_discard(s, "tab-temp", None, tx).expect("stash temp");
        assert!(s.preview.owners.get(preview_session).is_some());
        finish_discarded(s, stashed, false, false, tx);
    });

    assert!(rt.state.preview.owners.get(preview_session).is_none());
    assert!(!rt.state.preview.sessions.contains_key(preview_session));
    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(ui.closed.len(), 2);
    assert_eq!(ui.closed_restored.len(), 2);
    assert_eq!(ui.closed_derived_from.len(), 2);
    assert_eq!(ui.closed_unconfirmed_attempts.len(), 2);
    assert!(ui.closed_restored[0].contains("ses-restored-a"));
    assert!(ui.closed_restored[1].contains("ses-restored-b"));
    assert_eq!(ui.closed_derived_from[0].get("ses-other"), Some(&derived_a));
    assert_eq!(ui.closed_derived_from[1].get("ses-other"), Some(&derived_b));
    assert_eq!(
        ui.closed_unconfirmed_attempts[0]
            .get("ses-other")
            .map(String::as_str),
        Some("att-a"),
        "removing leading temporary archive must shift parallel provenance vectors in lockstep"
    );
    assert!(ui.closed_unconfirmed_attempts[1].is_empty());
    assert!(
        ui.closed_unconfirmed_id(&temp_ws, "ses-temp").is_none(),
        "successful temporary discard must release closed_unconfirmed locks for deleted project"
    );
    assert!(
        ui.closed_unconfirmed_id(&temp_ws, "ses-temp-edited")
            .is_none(),
        "successful temporary discard must release edited/cleared closed_unconfirmed locks for deleted project"
    );
    assert_eq!(
        ui.closed_unconfirmed_id(&other_a, "ses-other"),
        Some("att-a")
    );

    // Confirming att-a must erase only other_a and preserve independent other_b.
    let mut ui = rt.state.workspace.take().unwrap();
    super::super::drafts::confirm_unconfirmed_for(
        &mut rt.state,
        &mut ui,
        &other_a,
        "ses-other",
        "att-a",
    );
    rt.state.workspace = Some(ui);
    let ui = rt.state.workspace.as_ref().unwrap();
    assert!(!ui.closed[0].drafts.contains_key("ses-other"));
    assert_eq!(
        ui.closed[1].drafts.get("ses-other").map(String::as_str),
        Some("same"),
        "independent closed draft must remain untouched after late confirmation"
    );

    // Now verify finish_discarded(..., keep_drafts = true) (e.g. 404 fallback) respects
    // clear_authority: erases the matching restored copy while preserving an independent draft
    // and never writing a blanket empty tombstone.
    temp_ws.drafts.clear();
    temp_ws.drafts.insert("ses-indep".into(), "keep me".into());
    let mut old_restored_ws = temp_ws.clone();
    old_restored_ws.occurrence = 3;
    old_restored_ws.drafts.clear();
    old_restored_ws
        .drafts
        .insert("ses-indep".into(), "older restored text".into());
    let mut stashed_404_ws = temp_ws.clone();
    stashed_404_ws.occurrence = 2;
    stashed_404_ws.drafts.clear();
    let mut stashed_404_entry = entry("tab-temp-404".into(), Tab::Workspace(stashed_404_ws));
    stashed_404_entry.project = Some(temp_project);
    stashed_404_entry.binding = Some(backend);
    stashed_404_entry.cleared.insert("ses-indep".into());
    stashed_404_entry.clear_authority.insert(
        "ses-indep".into(),
        super::super::drafts::ClearAuthority::Copy(
            super::super::drafts::DraftCopy::from_workspace(&old_restored_ws, "ses-indep")
                .expect("draft copy"),
        ),
    );
    rt.update(|s, tx| {
        let ui = s.workspace.as_mut().unwrap();
        ui.closed.push(temp_ws.clone());
        ui.closed_restored.push(Default::default());
        ui.closed_derived_from.push(Default::default());
        ui.closed_unconfirmed_attempts.push(Default::default());
        ui.closed.push(old_restored_ws.clone());
        ui.closed_restored
            .push(std::collections::HashSet::from(["ses-indep".into()]));
        ui.closed_derived_from.push(Default::default());
        ui.closed_unconfirmed_attempts.push(Default::default());
        ui.entries.push(stashed_404_entry);
        let stashed = stash_for_discard(s, "tab-temp-404", None, tx).expect("stash 404");
        finish_discarded(s, stashed, true, false, tx);
    });
    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(ui.closed.len(), ui.closed_restored.len());
    assert_eq!(ui.closed.len(), ui.closed_derived_from.len());
    assert_eq!(ui.closed.len(), ui.closed_unconfirmed_attempts.len());
    assert!(
        !ui.closed[ui.closed.len() - 2]
            .drafts
            .contains_key("ses-indep"),
        "matching older restored copy must be erased by clear_authority during keep_drafts discard"
    );
    let last = ui.closed.last().unwrap();
    assert!(
        !last.drafts.contains_key("ses-indep"),
        "keep_drafts discard must not write a blanket empty tombstone"
    );
    let scope = super::super::ProjectScope::from_workspace(&temp_ws);
    let peek = super::super::drafts::peek_closed_state_for_scope(ui, &scope, "ses-indep", &[]);
    assert_eq!(
        peek.bundle.and_then(|b| b.text).as_deref(),
        Some("keep me"),
        "independent closed draft must remain visible after keep_drafts discard with non-matching clear_authority"
    );
}

#[test]
fn stashed_temporary_tab_protects_its_local_draft_from_blank_session_cleanup() {
    let mut rt = Runtime::new(
        crate::init(),
        crate::view,
        (800.0, 600.0),
        rune::Env::new(false, 1.0),
    );
    let mut ui = Ui::new();
    ui.fixture_ready();
    let temp_project = crate::catalog::Project {
        id: "ws-temp".into(),
        path: "/tmp/cleanup-guard".into(),
        temporary: true,
    };
    let mut open_ws = super::super::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/tmp/cleanup-guard".into(),
        project_name: None,
        temporary: true,
        occurrence: 1,
        workspace_id: None,
        active_session_id: Some("ses_other".into()),
        drafts: Default::default(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    };
    let mut open_entry = super::super::entry("tab-open".into(), Tab::Workspace(open_ws.clone()));
    open_entry.project = Some(temp_project.clone());
    open_entry.sessions = vec![codenomad_client::catalog::Session {
        id: "ses_blank".into(),
        title: "Blank".into(),
    }];
    ui.entries = vec![open_entry];
    ui.active = 0;

    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.project = Some(temp_project.clone());
    launcher.sessions = vec![codenomad_client::catalog::Session {
        id: "ses_blank".into(),
        title: "Blank".into(),
    }];
    rt.state.screen = crate::Screen::Launcher(Box::new(launcher));
    rt.state.workspace = Some(ui);

    assert!(
        !crate::workspace::session_cleanup_protected(&rt.state, "ws-temp", "ses_blank"),
        "without a stashed draft, ses_blank should be eligible for cleanup"
    );

    open_ws
        .drafts
        .insert("ses_blank".into(), "unsent draft on stashed tab".into());
    let stashed_entry = super::super::entry("tab-stashed".into(), Tab::Workspace(open_ws));
    let stashed = StashedTemporary {
        tab_key: "tab-stashed".into(),
        original_index: 0,
        was_active: false,
        created_blank_key: None,
        project: temp_project,
        backend: Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
        folder: "/tmp/cleanup-guard".into(),
        backend_id: None,
        server_id: None,
        entry: stashed_entry,
        return_focus: None,
    };
    rt.state.temporary.fixture_stash(stashed);

    assert!(
        crate::workspace::session_cleanup_protected(&rt.state, "ws-temp", "ses_blank"),
        "stashed temporary tab holding a local draft must protect its session from blank cleanup"
    );
}
