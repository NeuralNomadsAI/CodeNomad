use super::super::Tx;
use super::*;
use crate::{
    catalog::Session,
    workspace::{self, Tab},
};
use codenomad_client::bounded;
use serde_json::json;

#[test]
fn disabled_or_unconfirmed_preference_never_schedules_cleanup() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    state.workspace = Some(workspace::Ui::new());
    workspace::connected(&mut state);
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    {
        let l = state.screen.launcher_mut().unwrap();
        l.connection = Some(Backend::unauthenticated("http://127.0.0.1:1/").unwrap());
        l.project = Some(project.clone());
        l.sessions = vec![
            Session {
                id: "ses_new".into(),
                title: "New".into(),
            },
            Session {
                id: "ses_blank".into(),
                title: "Blank".into(),
            },
        ];
    }
    workspace::opened(&mut state, &project);

    // Unconfirmed config does not schedule destructive cleanup.
    schedule(&mut state, "ses_new");
    assert!(
        !state.workspace.as_ref().unwrap().entries[0]
            .blank_cleanup
            .active()
    );

    // Confirmed false also skips cleanup.
    crate::settings::fixture_config_doc(
        &mut state,
        json!({"settings": {"autoCleanupBlankSessions": false}}),
    );
    schedule(&mut state, "ses_new");
    assert!(
        !state.workspace.as_ref().unwrap().entries[0]
            .blank_cleanup
            .active()
    );
}

#[test]
fn closed_tab_and_linked_tab_drafts_protect_blank_sessions() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    let mut ui = workspace::Ui::new();
    ui.fixture_hydrate(workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![
            Tab::Workspace(workspace::Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws1".into()),
                active_session_id: Some("ses_new".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            }),
            Tab::Workspace(workspace::Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo-wt".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws2".into()),
                active_session_id: Some("ses_linked_open".into()),
                drafts: [("ses_linked_draft".into(), "wip".into())].into(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            }),
        ],
        active: Some(0),
    });
    ui.fixture_ready();
    ui.closed.push(workspace::Workspace {
        backend_id: None,
        server_id: None,
        folder: "/repo".into(),
        project_name: None,
        temporary: false,
        occurrence: 1,
        workspace_id: Some("ws1".into()),
        active_session_id: None,
        drafts: [("ses_closed_draft".into(), "saved draft".into())].into(),
        attachment_drafts: Default::default(),
        attachment_parts: Default::default(),
        view: Default::default(),
    });
    state.workspace = Some(ui);
    if let Some(l) = state.screen.launcher_mut() {
        l.sessions = vec![
            Session {
                id: "ses_new".into(),
                title: "New".into(),
            },
            Session {
                id: "ses_closed_draft".into(),
                title: "Closed".into(),
            },
            Session {
                id: "ses_free".into(),
                title: "Free".into(),
            },
        ];
        l.linked.rows = vec![
            Session {
                id: "ses_linked_open".into(),
                title: "Linked Open".into(),
            },
            Session {
                id: "ses_linked_draft".into(),
                title: "Linked Draft".into(),
            },
        ];
    }
    let ui_ref = state.workspace.as_ref().unwrap();
    assert!(locally_protected(ui_ref, 0, &state, "ses_closed_draft"));
    assert!(locally_protected(ui_ref, 0, &state, "ses_linked_open"));
    assert!(locally_protected(ui_ref, 0, &state, "ses_linked_draft"));
    assert!(!locally_protected(ui_ref, 0, &state, "ses_free"));
}

#[test]
fn disabling_auto_cleanup_mid_sweep_aborts_sweep() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    state.workspace = Some(workspace::Ui::new());
    workspace::connected(&mut state);
    crate::settings::fixture_config_doc(
        &mut state,
        json!({"settings": {"autoCleanupBlankSessions": true}}),
    );
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    {
        let l = state.screen.launcher_mut().unwrap();
        l.connection = Some(Backend::unauthenticated("http://127.0.0.1:1/").unwrap());
        l.project = Some(project.clone());
        l.sessions = vec![
            Session {
                id: "ses_new".into(),
                title: "New".into(),
            },
            Session {
                id: "ses_blank".into(),
                title: "Blank".into(),
            },
        ];
    }
    workspace::opened(&mut state, &project);
    schedule(&mut state, "ses_new");
    assert!(
        state.workspace.as_ref().unwrap().entries[0]
            .blank_cleanup
            .active()
    );
    crate::settings::fixture_config_doc(
        &mut state,
        json!({"settings": {"autoCleanupBlankSessions": false}}),
    );
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1000.0, 800.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(|s, tx| {
        let mut ui = s.workspace.take().unwrap();
        let _ = poll(s, &mut ui, tx);
        s.workspace = Some(ui);
    });
    assert!(
        !rt.state.workspace.as_ref().unwrap().entries[0]
            .blank_cleanup
            .active()
    );
}

#[test]
fn projects_disable_cleanup_retains_dispatched_delete() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    s.workspace = Some(workspace::Ui::new());
    workspace::connected(&mut s);
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    let l = s.screen.launcher_mut().unwrap();
    l.connection = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    l.project = Some(project.clone());
    l.sessions = vec![Session {
        id: "ses_del".into(),
        title: "Blank".into(),
    }];
    workspace::opened(&mut s, &project);
    crate::settings::fixture_config_doc(
        &mut s,
        json!({"settings":{"autoCleanupBlankSessions":true}}),
    );
    schedule(&mut s, "ses_new");
    let (done, reply) = bounded(1);
    let (cancel, _cancelled) = bounded(1);
    let sweep = s.workspace.as_mut().unwrap().entries[0]
        .blank_cleanup
        .sweep
        .as_mut()
        .unwrap();
    let session_id = sweep.candidates.pop_front().unwrap();
    sweep.in_flight = Some(InFlight {
        session_id,
        step: Step::Dispatch,
        aborted: false,
        cancel: Some(cancel),
        reply,
    });
    assert!(is_deleting_session(&s, "ws1", "ses_del"));
    crate::settings::fixture_config_doc(
        &mut s,
        json!({"settings":{"autoCleanupBlankSessions":false}}),
    );
    let mut tx = Tx::default();
    let mut ui = s.workspace.take().unwrap();
    poll(&mut s, &mut ui, &mut tx);
    s.workspace = Some(ui);
    assert!(is_deleting_session(&s, "ws1", "ses_del"));
    done.try_send(Ok(true)).unwrap();
    let mut ui = s.workspace.take().unwrap();
    poll(&mut s, &mut ui, &mut tx);
    assert!(s.screen.launcher().unwrap().sessions.is_empty());
    assert!(!ui.entries[0].blank_cleanup.active());
}

#[test]
fn second_session_creation_reuses_active_sweep_and_protects_both_new_sessions() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    state.workspace = Some(workspace::Ui::new());
    workspace::connected(&mut state);
    crate::settings::fixture_config_doc(
        &mut state,
        json!({"settings": {"autoCleanupBlankSessions": true}}),
    );
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    {
        let l = state.screen.launcher_mut().unwrap();
        l.connection = Some(Backend::unauthenticated("http://127.0.0.1:1/").unwrap());
        l.project = Some(project.clone());
        l.sessions = vec![
            Session {
                id: "ses_old".into(),
                title: "Old".into(),
            },
            Session {
                id: "ses_new_1".into(),
                title: "New 1".into(),
            },
        ];
    }
    workspace::opened(&mut state, &project);
    schedule(&mut state, "ses_new_1");

    // Creating a second session bumps catalogue_generation and adds ses_new_2.
    {
        let l = state.screen.launcher_mut().unwrap();
        l.catalogue_generation += 1;
        l.sessions.push(Session {
            id: "ses_new_2".into(),
            title: "New 2".into(),
        });
    }
    schedule(&mut state, "ses_new_2");

    let sweep = state.workspace.as_ref().unwrap().entries[0]
        .blank_cleanup
        .sweep
        .as_ref()
        .expect("sweep reused");
    assert!(sweep.protected.contains("ses_new_1"));
    assert!(sweep.protected.contains("ses_new_2"));
    assert_eq!(
        sweep.candidates.iter().cloned().collect::<Vec<_>>(),
        vec!["ses_old"]
    );
}

#[test]
fn auto_cleanup_protects_rebind_and_pending_drafts() {
    let mut state = crate::init();
    crate::gallery::shell::fixture(&mut state);
    state.workspace = Some(workspace::Ui::new());
    workspace::connected(&mut state);
    let project = Project {
        id: "ws1".into(),
        path: "/repo".into(),
        temporary: false,
    };
    {
        let l = state.screen.launcher_mut().unwrap();
        l.connection = Some(Backend::unauthenticated("http://127.0.0.1:1/").unwrap());
        l.project = Some(project.clone());
        l.sessions = vec![
            Session {
                id: "ses_rebind".into(),
                title: "Rebind".into(),
            },
            Session {
                id: "ses_pending".into(),
                title: "Pending".into(),
            },
            Session {
                id: "ses_free".into(),
                title: "Free".into(),
            },
        ];
        l.rebind_after_send = Some("ses_rebind".into());
    }
    workspace::opened(&mut state, &project);
    state.workspace.as_mut().unwrap().entries[0]
        .pending_drafts
        .insert("ses_pending".into());
    let ui = state.workspace.as_ref().unwrap();
    assert!(locally_protected(ui, 0, &state, "ses_rebind"));
    assert!(locally_protected(ui, 0, &state, "ses_pending"));
    assert!(!locally_protected(ui, 0, &state, "ses_free"));
}
