use super::super::*;

#[test]
fn ba106_authoritative_shell_row_unlocks_the_cached_tab_before_http_settlement() {
    use crate::transport::{Command, Event, PromptOutcome};
    let mut s = draft_state();
    bound(&mut s, &backend("ses_shell"));
    s.show_chat();
    let (sender, commands) = bounded(1);
    let (out, incoming) = bounded(2);
    s.commands = Some(sender);
    s.incoming = Some(incoming);
    s.phase = Phase::Ready;
    s.composer.shell_mode = true;
    s.draft = TextEdit::new("x".repeat(33 * 1024));
    let mut rt = runtime(s);
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Shell { attempt, .. } = commands.try_recv().unwrap() else {
        panic!("expected shell");
    };
    rt.update(new_tab);
    assert!(crate::workspace::state::tabs::close_blocked(&rt.state, 0));
    out.try_send(Event::ShellObserved {
        id: attempt.clone(),
    })
    .unwrap();
    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.0, tx);
        assert!(!crate::workspace::state::tabs::close_blocked(s, 0));
        close(s, "tab-0", tx);
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().entries.len(), 1);
    assert!(rt.state.command_receipts.has_for_session("ses_shell"));
    out.try_send(Event::PromptAcknowledged {
        attempted: attempt,
        outcome: PromptOutcome::Unconfirmed,
    })
    .unwrap();
    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.1, tx);
    });
    assert!(!rt.state.command_receipts.has_for_session("ses_shell"));
}

#[test]
fn ba106_late_shell_confirmation_preserves_an_independent_oversized_edit_after_rebind() {
    use crate::transport::{Command, PromptOutcome};
    let mut s = draft_state();
    let original = backend("ses_shell");
    bound(&mut s, &original);
    s.show_chat();
    let (sender, commands) = bounded(1);
    s.commands = Some(sender);
    s.phase = Phase::Ready;
    s.composer.shell_mode = true;
    s.draft = TextEdit::new("an earlier shell command");
    let mut rt = runtime(s);
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Shell { attempt, .. } = commands.try_recv().unwrap() else {
        panic!("expected shell");
    };
    let independent = "retained text ".repeat(3_000);
    rt.update(|s, tx| {
        crate::composer::settle_pending(s, PromptOutcome::Unconfirmed);
        s.draft = TextEdit::new(&independent);
        draft_changed(s, tx);
        s.draft = TextEdit::new(bound(s, &backend("ses_other")));
        s.draft = TextEdit::new(bound(s, &original));
        crate::composer::observe_shell(s, &attempt);
    });
    assert_eq!(rt.state.draft.text, independent);
    assert!(crate::workspace::state::tabs::close_blocked(&rt.state, 0));
}

#[test]
fn shell_restored_command_receipt_protects_blank_session() {
    let mut s = draft_state();
    let project = s.workspace.as_ref().unwrap().entries[0]
        .project
        .clone()
        .unwrap();
    let mut snapshot = s.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(w) = &mut snapshot.tabs[0] else {
        panic!()
    };
    w.view.pending_commands.insert(
        "msg_hold".into(),
        crate::workspace::SavedCommand {
            session: "ses_hold".into(),
            fingerprint: "a".repeat(64),
            draft_fingerprint: None,
            shell: true,
        },
    );
    let mut ui = Ui::new();
    ui.fixture_hydrate(
        crate::workspace::decode(&crate::workspace::encode(&snapshot).unwrap()).unwrap(),
    );
    ui.fixture_ready();
    s.workspace = Some(ui);
    let l = s.screen.launcher_mut().unwrap();
    l.project = Some(project.clone());
    l.sessions.push(Session {
        id: "ses_hold".into(),
        title: "Blank".into(),
    });
    opened(&mut s, &project);

    assert!(session_cleanup_protected(&s, &project.id, "ses_hold"));
    finish_saved_command(&mut s, "msg_hold", false);
    assert!(!session_cleanup_protected(&s, &project.id, "ses_hold"));
}

#[test]
fn shell_stale_catalogue_cannot_clear_linked_creation_hold() {
    for renewed in [false, true] {
        let mut s = draft_state();
        let entry = &mut s.workspace.as_mut().unwrap().entries[0];
        let l = s.screen.launcher_mut().unwrap();
        l.project = entry.project.clone();
        l.creation_uncertain = true;
        l.creation_uncertain_linked = Some("/linked".into());
        let (out, rx) = bounded(1);
        entry.catalogue = Default::default();
        entry.catalogue.urgent = true;
        entry.catalogue.request = Some((l.catalogue_generation, l.connection_generation, rx));
        if renewed {
            l.connection_generation += 1;
        }
        assert!(
            out.try_send(Some((
                crate::catalog::Sessions {
                    rows: vec![],
                    next: None
                },
                true,
                true,
                vec![],
                None,
            )))
            .is_ok()
        );
        catalogue::poll(&mut s, 1.0, &mut Tx::default());
        let l = s.screen.launcher().unwrap();
        assert_eq!(l.creation_uncertain, renewed);
        assert_eq!(
            l.creation_uncertain_linked.as_deref(),
            renewed.then_some("/linked")
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shell_remote_recent_after_failed_restore_keeps_remote_backend() {
    use crate::launcher::saved_server::{self, Selection};
    use codenomad_client::settings::servers::RemoteServerProfile;

    crate::platform::block_on(async {
        let home = crate::files::test_http::Http::new().await;
        let remote = crate::files::test_http::Http::new().await;
        let mut s = draft_state();
        s.show_launcher();
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(home.backend.clone());
        l.server_id = Some("home".into());
        l.project = None;
        saved_server::activate(
            l,
            Some(Selection::fixture_connected(
                RemoteServerProfile {
                    id: "studio".into(),
                    name: "Studio".into(),
                    base_url: remote.backend.base.clone(),
                    skip_tls_verify: false,
                    tls_pin: None,
                    ssh: None,
                    extra: Default::default(),
                },
                remote.backend.clone(),
                "remote".into(),
            )),
        );
        l.error = Some("rune.restore_error");
        let mut saved = workspace("ses_saved", "keep");
        saved.backend_id = Some("studio".into());
        saved.server_id = Some("remote".into());
        s.workspace.as_mut().unwrap().entries[0] = entry("tab-0".into(), Tab::Workspace(saved));

        crate::launcher::choose_project(&mut s, "/srv/other", &mut Tx::default());
        let l = s.screen.launcher().unwrap();
        assert!(l.pending);
        assert_eq!(l.openings.pending()[0].backend.base, remote.backend.base);
    });
}
