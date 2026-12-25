use super::*;
use crate::{
    files::test_http::{Http, wait_woken, wake_channel},
    platform, strings,
};
use serde_json::json;
use std::time::Duration;

#[test]
fn folder_paths_native_open_sends_the_exact_selected_folder() {
    platform::block_on(async {
        for path in ["/repo", r"/repo\", "/repo ", "", "   "] {
            let http = Http::new().await;
            let mut s = base_home_state();
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(http.backend.clone());
            l.folder = rune::TextEdit::new(path);
            launcher::open(&mut s, &mut rune::Tx::default());
            if path.trim().is_empty() {
                assert!(!s.screen.launcher().unwrap().pending);
                continue;
            }
            assert!(s.screen.launcher().unwrap().pending);
            let request = http.accept().await;
            assert!(request.header.starts_with("POST /api/workspaces "));
            assert_eq!(request.body["path"], path);
        }
    });
}

#[test]
fn a_folder_refused_for_an_outdated_opencode_offers_the_update() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = base_home_state();
        let (wake, woken) = wake_channel();
        let l = s.screen.launcher_mut().unwrap();
        l.wake = wake;
        l.connection = Some(http.backend.clone());
        l.folder = rune::TextEdit::new("/repo");
        launcher::open(&mut s, &mut rune::Tx::default());
        http.accept()
            .await
            .reply(
                426,
                json!({"error": "opencode_update_required",
                    "actualVersion": "2.6.6", "minimumVersion": "2.6.7"}),
            )
            .await;
        wait_woken(&woken, Duration::from_secs(3), "the refusal", || {
            let _ = launcher::poll(&mut s, &mut rune::Tx::default());
            !s.screen.launcher().unwrap().pending
        });
        let mut rt = Runtime::new(s, crate::view, (1280.0, 900.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        assert!(rt.find("launcher-opencode-update").is_some());
        let text = rt.a11y_json();
        assert!(text.contains("2.6.6") && text.contains("2.6.7"), "{text}");
    });
}

#[test]
fn the_update_notice_shows_above_a_conversation_kept_on_screen() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let refused = codenomad_client::catalog::CreationRefused {
        opencode: Some(codenomad_client::catalog::RefusedOpenCode::Missing),
    };
    launcher::opencode_update::record(
        s.screen.launcher_mut().unwrap(),
        &launcher::opencode_update::job_error("rune.restore_error", Box::new(refused)),
        false,
    );
    s.phase = crate::Phase::Failed;
    let mut rt = Runtime::new(s, crate::view, (1280.0, 900.0), Env::new(false, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    assert!(rt.find("launcher-opencode-update").is_some());
    assert!(rt.find("launcher-opencode-retry").is_some());
}

#[test]
fn a_project_without_a_conversation_is_ready_unless_one_stays_on_screen() {
    for (conversation_shown, expected) in
        [(false, crate::Phase::Ready), (true, crate::Phase::Failed)]
    {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = base_home_state();
            let (wake, woken) = wake_channel();
            let l = s.screen.launcher_mut().unwrap();
            l.wake = wake;
            l.connection = Some(http.backend.clone());
            l.folder = rune::TextEdit::new("/repo");
            s.phase = crate::Phase::Loading;
            if conversation_shown {
                let chat = crate::Screen::Chat { launcher: None };
                let crate::Screen::Launcher(l) = std::mem::replace(&mut s.screen, chat) else {
                    panic!("launcher screen");
                };
                s.screen = crate::Screen::Chat { launcher: Some(l) };
                s.phase = crate::Phase::Failed;
            }
            launcher::open(&mut s, &mut rune::Tx::default());
            let request = http.accept().await;
            let id = request.body["requestId"].clone();
            request
                .reply(
                    200,
                    json!({"id": "opened", "location": {"directory": "/repo"}, "requestId": id}),
                )
                .await;
            let sessions = http.accept().await;
            sessions.reply(200, json!({"data": [], "cursor": {}})).await;
            wait_woken(&woken, Duration::from_secs(3), "the project", || {
                let _ = launcher::poll(&mut s, &mut rune::Tx::default());
                s.screen.launcher().unwrap().project.is_some()
            });
            assert!(
                s.phase == expected,
                "conversation shown: {conversation_shown}"
            );
            assert!(conversation_shown || s.no_session_composer_active());
        });
    }
}
#[test]
fn selection_retry_repeats_failed_title_search() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(http.backend.clone());
        l.show_search = true;
        l.search = rune::TextEdit::new("Alpha");
        launcher::search::receive_fixture_error(&mut s, true);
        let mut rt = Runtime::new(s, crate::view, (1280.0, 900.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        let (x, y) = rt.find("refresh-sessions").expect("Retry");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let (wake, woken) = wake_channel();
        rt.state.screen.launcher_mut().unwrap().wake = wake;
        assert!(launcher::search::poll_fixture(&mut rt.state));
        // The project folder's own page comes first, so rows show before Git answers.
        let first = http.accept().await;
        let line = first.header.lines().next().unwrap();
        assert!(
            line.starts_with("GET /workspaces/header-windows/instance/api/session?")
                && line.contains("search=Alpha"),
            "Retry lost the title filter: {line}"
        );
        first.reply(200, json!({"data": [], "cursor": null})).await;
        wait_woken(&woken, Duration::from_secs(3), "first search page", || {
            launcher::search::poll_fixture(&mut rt.state)
        });
        assert!(launcher::search::poll_fixture(&mut rt.state));
        let inventory = http.accept().await;
        assert!(
            inventory
                .header
                .starts_with("GET /api/workspaces/header-windows/worktrees ")
        );
        inventory
            .reply(200, json!({"worktrees": [{"directory": "/linked"}]}))
            .await;
        let request = http.accept().await;
        let line = request.header.lines().next().unwrap();
        assert!(
            line.contains("search=Alpha"),
            "Retry lost the title filter: {line}"
        );
    });
}

#[test]
fn version_meta_hides_missing_ui_source_in_pill() {
    strings::with_locale("en", || {
        let missing_ui = super::super::VersionMeta::from_json(&serde_json::json!({
            "serverVersion": "0.1.0",
            "ui": { "source": "missing" }
        }))
        .expect("serverVersion keeps VersionMeta present");
        assert_eq!(missing_ui.ui_source, None);
        let pill = super::super::recent::format_version_pill(&missing_ui)
            .expect("version pill keeps app version");
        assert!(
            !pill.contains("missing") && !pill.contains("UI"),
            "version pill must hide UI (missing): got {pill:?}"
        );
        assert!(
            super::super::VersionMeta::from_json(&serde_json::json!({
                "ui": { "source": "missing" }
            }))
            .is_none(),
            "missing UI without serverVersion must omit version pill"
        );
        let bundled_ui = super::super::VersionMeta::from_json(&serde_json::json!({
            "serverVersion": "0.1.0",
            "ui": { "source": "bundled" },
            "updateFeed": "preview",
            "update": {
                "version": "1.2.0-dev-20261129-fe2abf08",
                "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-20261129-fe2abf08"
            },
            "latestRelease": {
                "version": "1.2.0-dev-20261129-fe2abf08",
                "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-20261129-fe2abf08"
            }
        }))
        .expect("bundled UI source stays present");
        assert_eq!(bundled_ui.ui_source.as_deref(), Some("bundled"));
        assert!(
            bundled_ui.update.is_none() && !bundled_ui.update_pending,
            "launcher must ignore Tauri /api/meta releases until Rune feed is wired"
        );
    });
}
