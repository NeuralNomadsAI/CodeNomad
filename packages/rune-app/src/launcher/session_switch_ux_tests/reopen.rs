//! A conversation whose local server was replaced: its folder opens again under a new ID.
use super::reconnect::{frame, open, opened};
use super::{Gates, SETTLE_DEADLINE, ux_fixture, ux_state};
use crate::{State, backend::Backend, catalog::Project, launcher::saved_server};
use rune::{Env, Runtime, edit::TextEdit};
use std::{sync::atomic::Ordering, time::Instant};

#[test]
fn a_replaced_server_keeps_the_reader_and_the_typed_draft() {
    reopened(false);
}

#[test]
fn a_folder_in_a_background_tab_opens_again_on_return() {
    reopened(true);
}

fn folder(rt: &Runtime<State>) -> Option<&str> {
    let launcher = rt.state.screen.launcher()?;
    launcher.project.as_ref().map(|project| project.id.as_str())
}

fn reopened(in_background: bool) {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        let base = backend.base.clone();
        let host = crate::platform::LocalHost::fixture(move || {
            let renewed = "renewed_session_token_012345678901234567890";
            crate::platform::ManagedRenewal::Renewed(
                Backend::connect_with_session_cookie(&base, "codenomad_session_test", renewed)
                    .unwrap(),
            )
        });
        let signals = host.signals();
        let launcher = state.screen.launcher_mut().unwrap();
        launcher.server_id = Some("ux-switch-fixture".into());
        launcher.host = Some(host);
        // Opened again now that the window has a local server: the tab is saved as local.
        let project = launcher.project.clone().unwrap();
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        state.workspace = Some(ui);
        crate::workspace::opened(&mut state, &project);
        crate::workspace::bound_with_adopt(&mut state, &initial, false);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();

        open(&mut rt, start, "ses-warm").await;
        for _ in 0..3 {
            frame(&mut rt, start).await;
        }
        for _ in 0..3 {
            rt.wheel(700.0, 420.0, 180.0);
            rt.frame(1.0 / 60.0);
        }
        for _ in 0..3 {
            frame(&mut rt, start).await;
        }
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));
        rt.state.draft = TextEdit::new("typed before the restart");
        let place = |rt: &Runtime<State>| {
            let bounds = rt.state.tool_diff_preferences.history_bounds.get();
            let reader = rt.state.reader.as_ref().unwrap();
            reader.bookmark_at(rt.state.transcript_display.reading(), bounds)
        };
        // The wheel glide and layout settle can lag the frames above on a
        // loaded builder. Capture the place only once it stops moving, as
        // the reopened bind recaptures it at that later point.
        let settle_deadline = Instant::now() + SETTLE_DEADLINE;
        let mut saved = place(&rt);
        let mut stable = 0;
        while stable < 3 {
            assert!(
                Instant::now() < settle_deadline,
                "the reading place did not settle"
            );
            frame(&mut rt, start).await;
            let current = place(&rt);
            stable = if current == saved { stable + 1 } else { 0 };
            saved = current;
        }
        let tab = crate::workspace::active_workspace(&rt.state)
            .unwrap()
            .0
            .to_owned();
        if in_background {
            // Another tab holds a folder of a saved server, which the local one never lists.
            rt.update(|s, tx| {
                crate::workspace::new_tab(s, tx);
                let project = Project {
                    id: "remote-folder".into(),
                    path: "/remote".into(),
                    temporary: false,
                };
                let remote = saved_server::Selection::fixture_connected(
                    serde_json::from_value(serde_json::json!({
                        "id": "remote", "name": "LAN", "baseUrl": "https://lan.example",
                    }))
                    .unwrap(),
                    Backend::unauthenticated("http://127.0.0.1:9/").unwrap(),
                    "srv-remote".into(),
                );
                let launcher = s.screen.launcher_mut().unwrap();
                launcher.saved_server = Some(remote);
                launcher.project = Some(project.clone());
                crate::workspace::opened(s, &project);
                s.screen.launcher_mut().unwrap().saved_server = None;
                crate::workspace::new_tab(s, tx);
            });
            frame(&mut rt, start).await;
        }

        gates.restarted.store(true, Ordering::SeqCst);
        signals.changed.store(true, Ordering::SeqCst);
        signals.replaced.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + SETTLE_DEADLINE;
        if in_background {
            while !rt.state.screen.launcher().unwrap().lost_project("owned") {
                assert!(Instant::now() < deadline, "the replacement was not seen");
                frame(&mut rt, start).await;
            }
            for _ in 0..5 {
                frame(&mut rt, start).await;
            }
            assert_eq!(folder(&rt), None, "the blank tab was taken over");
            let launcher = rt.state.screen.launcher().unwrap();
            assert!(!launcher.lost_project("remote-folder"));
            rt.update(|s, tx| crate::workspace::select(s, &tab, tx));
            // The New tab that was on screen meanwhile keeps no dot.
            let tabs = crate::workspace::tab_strip_projection(&rt.state)
                .unwrap()
                .tabs;
            assert!(tabs.last().unwrap().status.is_none());
        }
        while folder(&rt) != Some("reopened") || !opened(&rt, "ses-warm") {
            assert!(Instant::now() < deadline, "the folder was not opened again");
            frame(&mut rt, start).await;
        }
        // `opened` is already true while the restored scroll is still
        // deferred (`pending_scroll`); poll until the reader is back at the
        // saved place and stays there, so a later jump still fails.
        let deadline = Instant::now() + SETTLE_DEADLINE;
        let mut steady = 0;
        while steady < 10 {
            assert!(
                Instant::now() < deadline,
                "the reader did not stay at the saved place"
            );
            frame(&mut rt, start).await;
            steady = if place(&rt) == saved { steady + 1 } else { 0 };
        }
        assert_eq!(rt.scroll_at_bottom("history"), Some(false));
        assert_eq!(place(&rt), saved);
        assert_eq!(rt.state.draft.text, "typed before the restart");
    });
}

/// The connection to a saved server survives its restart: the panels move to the folder's new ID.
#[test]
fn a_restarted_saved_server_moves_the_panels_to_the_reopened_folder() {
    crate::platform::block_on(async {
        let gates = Gates::default();
        let (backend, _server, _frames) = ux_fixture(gates.clone()).await;
        backend.attest_server().await.unwrap();
        let (mut state, initial) = ux_state(&backend);
        let launcher = state.screen.launcher_mut().unwrap();
        launcher.server_id = Some("ux-switch-fixture".into());
        launcher.saved_server = Some(saved_server::Selection::fixture_connected(
            serde_json::from_value(serde_json::json!({
                "id": "studio", "name": "Studio", "baseUrl": "https://studio.example",
            }))
            .unwrap(),
            backend.clone(),
            "ux-switch-fixture".into(),
        ));
        let project = launcher.project.clone().unwrap();
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        state.workspace = Some(ui);
        crate::workspace::opened(&mut state, &project);
        crate::workspace::bound_with_adopt(&mut state, &initial, false);
        crate::git::connected_placed(&mut state, &initial, "root");
        crate::transport::start_bound_at(&mut state, initial, None, false, None, None);
        let mut rt = Runtime::new(state, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        let start = Instant::now();
        open(&mut rt, start, "ses-warm").await;

        rt.state.draft = TextEdit::new("typed before the restart");
        gates.restarted.store(true, Ordering::SeqCst);
        rt.update(|s, _| {
            let launcher = s.screen.launcher_mut().unwrap();
            launcher.lose_saved_server_project();
        });
        let deadline = Instant::now() + SETTLE_DEADLINE;
        while folder(&rt) != Some("reopened") || !opened(&rt, "ses-warm") {
            assert!(Instant::now() < deadline, "the folder was not opened again");
            frame(&mut rt, start).await;
        }
        assert_eq!(rt.state.files.as_ref().unwrap().workspace_id(), "reopened");
        assert_eq!(rt.state.draft.text, "typed before the restart");
    });
}
