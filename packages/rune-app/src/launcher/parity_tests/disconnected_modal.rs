use super::*;
use crate::{launcher::disconnected, settings, strings};
use rune_theme_codenomad::launcher::dialogs;

#[test]
fn disconnected_modal_shows_details_blocks_escape_and_closes_instance_tab() {
    strings::with_locale("fr", || {
        let s = base_home_state();
        let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
        rt.on_key = Some(|s, event, tx| strings::with_locale("fr", || shell::keys(s, event, tx)));
        // Switch from New tab back to the open alpha workspace tab.
        rt.update(|s, tx| {
            let tab_key = workspace::open_tab_for_folder(s, "/Users/alice/work/alpha").unwrap();
            workspace::select(s, &tab_key, tx);
        });
        settle(&mut rt);
        let before_tabs = rt.state.workspace.as_ref().unwrap().tab_count();
        assert_eq!(before_tabs, 2);

        // Show Instance Disconnected modal for the active workspace.
        rt.update(|s, tx| {
            let tab_key = workspace::open_tab_for_folder(s, "/Users/alice/work/alpha");
            disconnected::show(
                s,
                "p-alpha".into(),
                tab_key,
                Some("/Users/alice/work/alpha".into()),
                Some("Process exited with code 1".into()),
                tx,
            );
        });
        settle(&mut rt);

        assert!(disconnected::is_open(&rt.state));
        assert!(rt.find(dialogs::DISCONNECTED_DIALOG).is_some());
        let texts: Vec<_> = rt.elements().into_iter().filter_map(|n| n.text).collect();
        assert!(texts.iter().any(|t| t == "Instance déconnectée"));
        assert!(texts.iter().any(|t| t == "Process exited with code 1"));
        assert!(texts.iter().any(|t| t == "/Users/alice/work/alpha"));
        assert!(texts.iter().any(|t| t == "Fermer l'onglet"));

        // Modal must survive input_scope renewal (e.g. show_chat/activate transitions).
        rt.update(|s, _| {
            s.renew_scope();
        });
        settle(&mut rt);
        assert!(
            disconnected::is_open(&rt.state),
            "disconnected modal must stay visible across input_scope renewals"
        );

        // Escape must NOT silently dismiss the disconnected modal.
        send_key(&mut rt, Key::Escape, Mods::default());
        assert!(disconnected::is_open(&rt.state));

        // Clicking "Fermer l'onglet" dismisses the modal AND closes the dead workspace tab.
        click(&mut rt, dialogs::DISCONNECTED_CLOSE_BUTTON);
        assert!(!disconnected::is_open(&rt.state));
        assert!(
            workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha").is_none(),
            "closing disconnected instance must close its workspace tab"
        );
    });
}

#[test]
fn disconnected_modal_never_strands_user_when_close_is_busy_or_blocked() {
    strings::with_locale("fr", || {
        let mut s = base_home_state();
        settings::fixture_config(
            &mut s,
            "http://127.0.0.1:9/",
            serde_json::json!({ "locale": "fr" }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "fr",
                "recentFolders": [
                    { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 }
                ]
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1280.0, 800.0), Env::new(false, 1.0));
        rt.on_key = Some(|s, event, tx| strings::with_locale("fr", || shell::keys(s, event, tx)));
        rt.update(|s, tx| {
            let tab_key = workspace::open_tab_for_folder(s, "/Users/alice/work/alpha").unwrap();
            workspace::select(s, &tab_key, tx);
        });
        settle(&mut rt);
        rt.update(|s, tx| {
            let tab_key = workspace::open_tab_for_folder(s, "/Users/alice/work/alpha");
            // Simulate a transient busy launcher so close_ordinary returns early.
            if let Some(l) = s.screen.launcher_mut() {
                l.pending = true;
            }
            disconnected::show(
                s,
                "p-alpha".into(),
                tab_key,
                Some("/Users/alice/work/alpha".into()),
                None,
                tx,
            );
        });
        settle(&mut rt);
        assert!(disconnected::is_open(&rt.state));

        // Clicking "Fermer l'instance" must dismiss the modal immediately (never strand the user).
        click(&mut rt, dialogs::DISCONNECTED_CLOSE_BUTTON);
        assert!(
            !disconnected::is_open(&rt.state),
            "disconnected modal must dismiss even when close_ordinary is transiently busy"
        );
        // Tab is still open while busy, then closes once busy clears and poll runs.
        assert!(workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha").is_some());
        rt.update(|s, tx| {
            if let Some(l) = s.screen.launcher_mut() {
                l.pending = false;
            }
            disconnected::poll(s, tx);
        });
        settle(&mut rt);
        assert!(
            workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha").is_none(),
            "deferred disconnected tab close must complete once busy clears"
        );
    });
}
