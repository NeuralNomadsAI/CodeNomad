use super::*;
use crate::components::button;
use rune::{Cx, Env, Runtime};

fn view(s: &State, _: &mut Cx<State>) -> El {
    let action = if s.paging {
        button_tx(
            "action",
            t("rune.refresh"),
            false,
            crate::screen::action_tx(&s.input_scope, |s, tx| {
                s.draft.text.push_str("accepted");
                tx.focus("destination", true);
            }),
        )
    } else {
        button(
            "action",
            t("rune.refresh"),
            false,
            crate::screen::action(&s.input_scope, |s| s.draft.text.push_str("accepted")),
        )
    };
    col()
        .child(action)
        .child(text(t("rune.refresh")).key("destination").focusable(true))
}

#[test]
fn queued_actions_keep_their_screen_scope_and_tx() {
    for tx in [false, true] {
        let mut s = crate::init();
        s.paging = tx;
        let mut rt = Runtime::new(s, view, (320.0, 180.0), Env::new(false, 1.0));
        rt.frame(1.0);
        let (x, y) = rt.find("action").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        // The gesture is queued against the old tree when a session replaces its scope.
        rt.state.renew_scope();
        rt.frame(0.02);
        assert!(rt.state.draft.text.is_empty());

        rt.update(|_, _| {});
        rt.frame(0.02);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert_eq!(rt.state.draft.text, "accepted");
        let destination = rt
            .elements()
            .into_iter()
            .find(|node| node.key.as_deref() == Some("destination"))
            .unwrap();
        assert_eq!(destination.focused, tx);
    }
}

fn web_view(s: &State, cx: &mut Cx<State>) -> El {
    cx.web_focus();
    view(s, cx)
}

#[test]
fn web_focus_keyboard_actions_keep_their_screen_scope_and_tx() {
    for transactional in [false, true] {
        for key in [rune::Key::Enter, rune::Key::Text(" ".into())] {
            let mut s = crate::init();
            s.paging = transactional;
            let mut rt = Runtime::new(s, web_view, (320.0, 180.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.update(|_, tx| tx.focus("action", true));
            rt.frame(0.0);
            let event = rune::KeyEvent {
                key,
                mods: rune::Mods::default(),
            };
            rt.key(event.clone());
            rt.state.renew_scope();
            rt.frame(0.0);
            rt.key_up(event.clone());
            rt.frame(0.0);
            assert!(
                rt.state.draft.text.is_empty(),
                "queued activation keeps old screen scope"
            );
            assert!(
                !rt.elements()
                    .iter()
                    .any(|node| node.key.as_deref() == Some("destination") && node.focused)
            );

            rt.update(|_, _| {});
            rt.frame(0.0);
            rt.key(event.clone());
            rt.frame(0.0);
            rt.key_up(event);
            rt.frame(0.0);
            assert_eq!(rt.state.draft.text, "accepted");
            let destination = rt
                .elements()
                .into_iter()
                .find(|node| node.key.as_deref() == Some("destination"))
                .unwrap();
            assert_eq!(
                destination.focused, transactional,
                "original Tx reaches the destination"
            );
        }
    }
}

fn launcher_state() -> State {
    let mut s = crate::init();
    s.screen = crate::Screen::Launcher(Box::new(launcher::Launcher::fixture()));
    s
}

fn product_root_with_probe(s: &State, cx: &mut Cx<State>) -> El {
    let probe = text(t("rune.refresh"))
        .key("web-focus-probe")
        .role("button")
        .label(t("rune.refresh"))
        .on_press(|_: &mut State| {});
    col().child(probe).child(crate::view(s, cx))
}

#[test]
fn product_root_enables_web_focus_for_launcher_controls() {
    let mut rt = Runtime::new(
        launcher_state(),
        product_root_with_probe,
        (960.0, 640.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    // Without .focusable(true), a pressable role="button" only takes focus when
    // crate::view enables Cx::web_focus() through settings::render.
    rt.update(|_, tx| tx.focus("web-focus-probe", true));
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("web-focus-probe") && node.focused),
        "product root must enable shared web_focus so pressable buttons without focusable(true) take focus"
    );
}

#[test]
fn launcher_address_and_password_fields_preserve_focus_editing_and_a11y() {
    let mut s = launcher_state();
    s.screen.launcher_mut().unwrap().address = rune::TextEdit::new("");
    let mut rt = Runtime::new(s, crate::view, (960.0, 640.0), Env::new(false, 1.0));
    rt.frame(0.0);

    let click_and_type = |rt: &mut Runtime<State>, key: &str, text: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(text.into()),
            mods: rune::Mods::default(),
        });
        rt.frame(0.02);
    };

    click_and_type(&mut rt, "server-address", "https://demo.local:9898");
    click_and_type(&mut rt, "server-password", "s3cr3t-launcher-pass");

    let l = rt.state.screen.launcher().unwrap();
    assert_eq!(l.address.text, "https://demo.local:9898");
    assert_eq!(l.password.text, "s3cr3t-launcher-pass");

    let elements = rt.elements();
    let addr = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("server-address"))
        .unwrap();
    let pass = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("server-password"))
        .unwrap();
    assert_eq!(addr.role, "textbox");
    assert_eq!(pass.role, "textbox");
    assert!(
        !elements
            .iter()
            .any(|n| n.text.as_deref() == Some("s3cr3t-launcher-pass")),
        "secure launcher password must never leak into ElementInfo::text"
    );
    let a11y = rt.a11y_json();
    assert!(a11y.contains("https://demo.local:9898"));
    assert!(
        !a11y.contains("s3cr3t-launcher-pass"),
        "secure launcher password must never leak into a11y_json"
    );
}

#[test]
fn direct_recovery_fields_mount_inside_dialog_without_leaking_password() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    crate::chat::authentication::expired(
        &mut s,
        codenomad_client::transport::Authentication {
            backend,
            confirmed: true,
        },
    );
    let mut rt = Runtime::new(s, crate::view, (960.0, 640.0), Env::new(false, 1.0));
    rt.frame(0.0);

    let elements = rt.elements();
    let dialog = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("direct-recovery-dialog"))
        .unwrap();
    let user = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("direct-recovery-username"))
        .unwrap();
    let pass = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("direct-recovery-password"))
        .unwrap();
    assert_eq!(dialog.role, "dialog");
    let dialog_prefix = format!("{}/", dialog.path);
    assert!(
        user.path.starts_with(&dialog_prefix) && pass.path.starts_with(&dialog_prefix),
        "username and password must be descendants of the recovery dialog"
    );
    let has_intervening_scope = |field_path: &str| {
        elements.iter().any(|n| {
            n.path.starts_with(&dialog_prefix)
                && field_path.starts_with(&format!("{}/", n.path))
                && matches!(n.role, "form" | "dialog" | "alertdialog")
        })
    };
    assert!(
        !has_intervening_scope(&user.path) && !has_intervening_scope(&pass.path),
        "no intermediate form or dialog scope may split recovery username and password"
    );

    let (ux, uy) = rt.find("direct-recovery-username").unwrap();
    rt.pointer_down(ux, uy);
    rt.pointer_up(ux, uy);
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("-admin".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);

    let (px, py) = rt.find("direct-recovery-password").unwrap();
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("s3cr3t-recovery-pass".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);

    assert_eq!(
        rt.state.direct_authentication.username.text,
        "codenomad-admin"
    );
    assert_eq!(
        rt.state.direct_authentication.password.text,
        "s3cr3t-recovery-pass"
    );
    assert!(
        !rt.a11y_json().contains("s3cr3t-recovery-pass"),
        "secure recovery password must never leak into a11y_json"
    );
}

#[test]
fn recent_folder_display_and_keys_match_solid_contract() {
    let split = |p| {
        let (base, dir) = recent::split_folder_path(p);
        (base.into_owned(), dir)
    };
    assert_eq!(
        split("/Users/alice/work/app"),
        ("app".into(), "/Users/alice/work")
    );
    assert_eq!(split("D:\\CodeNomad\\"), ("CodeNomad".into(), "D:"));
    assert_eq!(split("C:\\"), ("C:\\".into(), ""));
    assert_eq!(split("/"), ("/".into(), ""));
    assert_eq!(
        split("\\\\srv\\share\\repo"),
        ("repo".into(), "\\\\srv\\share")
    );
    assert_eq!(
        recent::project_display_name("/Users/alice/work/app", None),
        "app"
    );
    assert_eq!(
        recent::project_display_name("/Users/alice/work/app", Some("  Custom App  ")),
        "Custom App"
    );
    assert_eq!(recent::display_path("/Users/alice/work/app"), "~/work/app");
    assert_eq!(recent::display_path("/home/bob/src"), "~/src");
    assert_eq!(
        recent::display_path("C:\\Users\\Admin\\CodeNomad"),
        "~\\CodeNomad"
    );
    assert_eq!(
        recent::display_path("C:/Users/Admin/CodeNomad"),
        "~/CodeNomad"
    );
    assert_eq!(recent::display_path("D:\\CodeNomad"), "D:\\CodeNomad");

    assert_eq!(recent::split_folder_path("C:/").0.as_ref(), "C:\\");
    assert_eq!(recent::display_path("/Users/"), "/Users/");
    assert_eq!(recent::display_path("/Users//alice"), "/Users//alice");
    assert_eq!(
        recent::path_menu_key("C:/Users/Alice/Repo/"),
        recent::path_menu_key("c:\\users\\alice\\repo")
    );
    assert_eq!(
        recent::recent_row_key("C:/Users/Alice/Repo/"),
        recent::recent_row_key("c:\\users\\alice\\repo")
    );
    assert_eq!(
        recent::open_badge_key("C:/Users/Alice/Repo/"),
        recent::open_badge_key("c:\\users\\alice\\repo")
    );

    crate::strings::with_locale("en", || {
        assert_eq!(recent::format_item_count(1), "1 item");
        assert_eq!(recent::format_item_count(3), "3 items");
        assert_eq!(recent::format_relative_time(10_000, 15_000), "just now");
        assert_eq!(recent::format_relative_time(0, 5 * 60_000), "5m ago");
        assert_eq!(recent::format_relative_time(0, 2 * 3_600_000), "2h ago");
        assert_eq!(recent::format_relative_time(0, 3 * 86_400_000), "3d ago");
    });
}

fn holding_backend() -> crate::backend::Backend {
    static LISTENER: std::sync::OnceLock<std::net::TcpListener> = std::sync::OnceLock::new();
    let listener = LISTENER.get_or_init(|| std::net::TcpListener::bind("127.0.0.1:0").unwrap());
    let addr = listener.local_addr().unwrap();
    crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap()
}

pub(super) fn connected_home_state() -> State {
    let mut s = launcher_state();
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let backend = holding_backend();
    let open_project = crate::catalog::Project {
        id: "p-alpha".into(),
        path: "/Users/alice/work/alpha".into(),
        temporary: false,
    };
    let closed_project = crate::catalog::Project {
        id: "p-beta".into(),
        path: "/Users/alice/work/beta".into(),
        temporary: false,
    };
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend);
        l.server_id = Some("srv-1".into());
        l.projects = vec![open_project.clone(), closed_project];
        l.project = Some(open_project.clone());
    }
    workspace::opened(&mut s, &open_project);
    settings::fixture_state(
        &mut s,
        serde_json::json!({
            "recentFolders": [
                { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 },
                { "path": "/Users/alice/work/beta", "lastAccessed": 4000 }
            ]
        }),
    );
    let mut rt = Runtime::new(s, crate::view, (1040.0, 720.0), Env::new(false, 1.0));
    rt.update(workspace::new_tab);
    rt.state
}

#[test]
fn home_view_adapts_between_two_columns_on_desktop_and_stacked_on_mobile() {
    let mut s = connected_home_state();
    s.screen.launcher_mut().unwrap().version_meta =
        Some(launcher::VersionMeta::fixture_local_servers());
    let mut desktop = Runtime::new(s, crate::view, (1040.0, 720.0), Env::new(false, 1.0));
    desktop.frame(0.0);
    desktop.frame(0.02);
    let elements = desktop.elements();
    let browse = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("launcher-browse-card"))
        .expect("browse card on desktop");
    let recent = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("launcher-recent-card"))
        .expect("recent card on desktop");
    assert!(
        browse.rect[0] + browse.rect[2] <= recent.rect[0] + 1.0,
        "desktop cards must sit side by side: browse={:?} recent={:?}",
        browse.rect,
        recent.rect
    );
    assert!(
        recent.rect[0] + recent.rect[2] <= 1040.0 + 0.5,
        "right column must stay inside viewport: recent={:?}",
        recent.rect
    );
    assert!(desktop.find("launcher-home-columns-desktop").is_some());
    assert!(desktop.find("folder-path").is_none());
    assert!(desktop.find("open-folder").is_none());
    assert!(desktop.find(launcher::server_add::INPUT_KEY).is_some());
    assert!(desktop.find(launcher::server_add::SUBMIT_KEY).is_some());
    assert!(desktop.find("browse").is_some());
    assert!(desktop.find("project-p-alpha").is_some());
    assert!(desktop.find("project-p-beta").is_some());
    let submit_rect = elements
        .iter()
        .find(|n| n.key.as_deref() == Some(launcher::server_add::SUBMIT_KEY))
        .expect("server add submit button")
        .rect;
    assert!(
        submit_rect[0] + submit_rect[2] <= browse.rect[0] + browse.rect[2] + 0.5,
        "server add button must fit inside browse card: submit={submit_rect:?} browse={:?}",
        browse.rect
    );

    let mut mobile = Runtime::new(
        connected_home_state(),
        crate::view,
        (390.0, 844.0),
        Env::new(false, 1.0),
    );
    mobile.frame(0.0);
    mobile.frame(0.02);
    let m_elements = mobile.elements();
    let m_browse = m_elements
        .iter()
        .find(|n| n.key.as_deref() == Some("launcher-browse-card"))
        .expect("browse card on mobile");
    let m_recent = m_elements
        .iter()
        .find(|n| n.key.as_deref() == Some("launcher-recent-card"))
        .expect("recent card on mobile");
    assert!(
        m_browse.rect[1] + m_browse.rect[3] <= m_recent.rect[1] + 1.0,
        "mobile cards must stack vertically: browse={:?} recent={:?}",
        m_browse.rect,
        m_recent.rect
    );
    assert!(mobile.find("launcher-home-columns-stacked").is_some());
}

#[test]
fn rendered_saved_server_rejects_a_changed_destination() {
    let mut s = connected_home_state();
    s.screen.launcher_mut().unwrap().version_meta =
        Some(launcher::VersionMeta::fixture_local_servers());
    let servers = |url: &str| {
        serde_json::json!({
            "remoteServers": [{"id":"studio", "name":"Studio", "baseUrl":url}]
        })
    };
    settings::fixture_state(&mut s, servers("https://studio.test"));
    let mut rt = Runtime::new(s, crate::view, (1040.0, 720.0), Env::new(false, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    let (x, y) = rt.find("launcher-saved-server-studio").unwrap();
    settings::fixture_state(&mut rt.state, servers("https://studio.test:9443"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.state.screen.launcher().unwrap().saved_server.is_none());
}

#[test]
fn rendered_recent_actions_stay_bound_to_the_browsed_server() {
    for key in [
        recent::open_badge_key("/Users/alice/work/alpha"),
        "project-p-alpha".to_owned(),
    ] {
        let mut s = connected_home_state();
        s.screen.launcher_mut().unwrap().version_meta =
            Some(launcher::VersionMeta::fixture_local_servers());
        let recents = settings::recent_folders_raw(&s).unwrap();
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "recentFolders": recents,
                "remoteServers": [{"id":"studio", "name":"Studio", "baseUrl":"https://studio.test"}]
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1040.0, 720.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        assert!(rt.find("launcher-saved-server-studio").is_some());
        let (x, y) = rt.find(&key).unwrap();
        let remote = launcher::saved_server::Selection::fixture_connected(
            settings::remote_servers_snapshot(&rt.state).remove(0),
            holding_backend(),
            "studio".into(),
        );
        assert!(launcher::saved_server::activate(
            rt.state.screen.launcher_mut().unwrap(),
            Some(remote)
        ));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(workspace::active_workspace(&rt.state).is_none(), "{key}");
        assert!(!rt.state.screen.launcher().unwrap().pending, "{key}");
    }
}

#[test]
fn home_view_open_badge_switches_tab_and_recent_menu_renames_and_removes() {
    let mut rt = Runtime::new(
        connected_home_state(),
        crate::view,
        (1040.0, 720.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.02);

    // Alpha is open in tab-0; beta is closed -> only alpha gets the OPEN badge.
    assert!(crate::shell::launcher_replaces_project(&rt.state));
    let alpha_open_key = recent::open_badge_key("/Users/alice/work/alpha");
    let beta_open_key = recent::open_badge_key("/Users/alice/work/beta");
    assert!(rt.find(&alpha_open_key).is_some());
    assert!(rt.find(&beta_open_key).is_none());

    // Open menu on beta by stable path key, click Rename, reject empty commit, then commit new name.
    let beta_menu = recent::path_menu_key("/Users/alice/work/beta");
    let beta_trigger = format!("{beta_menu}:trigger");
    let (mx, my) = rt.find(&beta_trigger).unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let (rx, ry) = rt
        .find(&format!("{beta_menu}:item:rename"))
        .expect("rename item in recent actions menu");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.02);
    rt.update(|s, tx| {
        launcher::poll(s, tx);
    });
    rt.frame(0.02);
    assert!(
        crate::shell::tab_rename::is_open(&rt.state),
        "Rename action must open shared ProjectRenameDialog"
    );
    // Clearing to whitespace and committing keeps the dialog open on a recent folder.
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("   ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    rt.update(crate::shell::tab_rename::commit);
    rt.frame(0.02);
    assert!(
        crate::shell::tab_rename::is_open(&rt.state),
        "Empty rename on recent folder must keep dialog open"
    );
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("Beta Custom".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    rt.update(crate::shell::tab_rename::commit);
    rt.frame(0.02);
    assert!(!crate::shell::tab_rename::is_open(&rt.state));
    let beta_entry = recent::collect_recent_entries(&rt.state)
        .into_iter()
        .find(|e| e.path == "/Users/alice/work/beta")
        .unwrap();
    assert_eq!(beta_entry.display_name, "Beta Custom");

    // Empty rename input leaves existing custom name intact.
    launcher::rename_recent(&mut rt.state, "/Users/alice/work/beta", "   ");
    let beta_after_empty = recent::collect_recent_entries(&rt.state)
        .into_iter()
        .find(|e| e.path == "/Users/alice/work/beta")
        .unwrap();
    assert_eq!(beta_after_empty.display_name, "Beta Custom");

    // Open menu on beta again and Remove from recent.
    let (mx, my) = rt.find(&beta_trigger).unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.02);
    let (dx, dy) = rt
        .find(&format!("{beta_menu}:item:remove"))
        .expect("remove item in recent actions menu");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    rt.update(|s, tx| {
        launcher::poll(s, tx);
    });
    rt.frame(0.02);
    assert!(
        recent::collect_recent_entries(&rt.state)
            .iter()
            .all(|e| e.path != "/Users/alice/work/beta"),
        "Removed project must disappear from recent entries"
    );

    // Clicking the OPEN badge on alpha switches away from the blank New tab to tab-0.
    assert!(
        workspace::active_workspace(&rt.state).is_none(),
        "Blank New tab must be active before clicking OPEN badge"
    );
    let alpha_tab_key = workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha")
        .expect("alpha open tab key");
    let (ox, oy) = rt.find(&alpha_open_key).unwrap();
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.02);
    assert_eq!(
        workspace::active_workspace(&rt.state).map(|(key, w)| (key, w.folder.as_str())),
        Some((alpha_tab_key.as_str(), "/Users/alice/work/alpha")),
        "OPEN badge must switch the active tab from the blank tab to alpha"
    );
    assert!(
        !crate::shell::launcher_replaces_project(&rt.state),
        "Home view must give way to the selected open project tab"
    );

    // Opening a fresh blank tab and clicking the alpha recent ROW (not its OPEN badge)
    // must open a second independent occurrence instead of switching back to tab-0.
    rt.update(|s, tx| {
        workspace::new_tab(s, tx);
    });
    rt.frame(0.02);
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 3);
    assert!(workspace::active_workspace(&rt.state).is_none());
    let alpha_row_key = "project-p-alpha";
    let (rx, ry) = rt.find(alpha_row_key).expect("alpha recent row");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.02);
    assert!(
        workspace::active_workspace(&rt.state).is_none(),
        "clicking the recent row must stay on the blank tab to open an independent occurrence"
    );
    assert_eq!(
        rt.state.screen.launcher().map(|l| l.folder.text.as_str()),
        Some("/Users/alice/work/alpha")
    );
    assert!(
        rt.state.screen.launcher().is_some_and(|l| l.pending),
        "clicking the recent row for an already-open project must start opening a second tab"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_view_recents_sort_and_patch_persistence_coalescing_and_rollback() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let patches: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    let fail_next = Arc::new(AtomicBool::new(false));
    let gate_first = Arc::new(AtomicBool::new(false));
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    let (entered_tx, entered_rx) = mpsc::channel::<()>();

    let mut s = connected_home_state();
    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    s.screen.launcher_mut().unwrap().connection = Some(backend);
    let mut saved = serde_json::json!({
        "recentFolders": [
            { "path": "/Users/alice/work/alpha", "lastAccessed": 1000, "projectName": "Alpha Saved" },
            { "path": "/Users/alice/work/gamma", "lastAccessed": 5000 },
            { "path": "/Users/alice/work/beta", "lastAccessed": 3000, "projectName": "Beta Saved" }
        ]
    });
    settings::fixture_state(&mut s, saved.clone());

    let patches_srv = patches.clone();
    let fail_srv = fail_next.clone();
    let gate_srv = gate_first.clone();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_len = 0usize;
            loop {
                let Ok(n) = stream.read(&mut chunk) else {
                    break;
                };
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none()
                    && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos + 4);
                    let headers = String::from_utf8_lossy(&buf[..pos]);
                    for line in headers.lines() {
                        if let Some((k, v)) = line.split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                if let Some(end) = header_end
                    && buf.len() >= end + content_len
                {
                    break;
                }
            }
            let Some(end) = header_end else {
                continue;
            };
            let patch = buf.starts_with(b"PATCH /api/storage/state/ui ");
            if patch && gate_srv.swap(false, Ordering::SeqCst) {
                let _ = entered_tx.send(());
                let _ = gate_rx.recv();
            }
            let should_fail = patch && fail_srv.swap(false, Ordering::SeqCst);
            if patch {
                let body: serde_json::Value =
                    serde_json::from_slice(&buf[end..end + content_len]).unwrap();
                patches_srv.lock().unwrap().push(body.clone());
                if !should_fail {
                    saved = body;
                }
            }
            let response = if should_fail {
                "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_owned()
            } else {
                let payload = saved.to_string();
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                )
            };
            let _ = stream.write_all(response.as_bytes());
        }
    });

    // 1. Entries must sort by lastAccessed descending regardless of input order.
    let entries = recent::collect_recent_entries(&s);
    let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "/Users/alice/work/gamma",
            "/Users/alice/work/beta",
            "/Users/alice/work/alpha",
        ],
        "Recent entries must sort newest lastAccessed first"
    );
    assert_eq!(entries[1].display_name, "Beta Saved");
    assert_eq!(entries[2].display_name, "Alpha Saved");

    let mut rt = Runtime::new(s, crate::view, (1040.0, 720.0), Env::new(false, 1.0));
    rt.frame(0.0);

    // 2. Renaming an open tab via tab_rename persists projectName to recentFolders.
    let alpha_tab = workspace::open_tab_for_folder(&rt.state, "/Users/alice/work/alpha")
        .expect("alpha open tab");
    rt.update(|s, tx| {
        assert!(tab_rename::open_for_tab(s, &alpha_tab, tx));
    });
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("Alpha Persisted".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    rt.update(tab_rename::commit);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let mut settled = false;
        rt.update(|s, tx| {
            if launcher::poll(s, tx) && s.screen.launcher().unwrap().custom_names.is_empty() {
                settled = true;
            }
        });
        if settled {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(
        rt.state.screen.launcher().unwrap().custom_names.is_empty(),
        "custom_names must clear once server PATCH settles"
    );
    let persisted = settings::recent_folders(&rt.state);
    assert_eq!(
        persisted
            .iter()
            .find(|(p, _, _)| p == "/Users/alice/work/alpha")
            .and_then(|(_, _, name)| name.as_deref()),
        Some("Alpha Persisted")
    );

    // 3. Back-to-back mutations while a PATCH is in flight coalesce without dropping either edit.
    gate_first.store(true, Ordering::SeqCst);
    launcher::rename_recent(&mut rt.state, "/Users/alice/work/beta", "Beta V2");
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("first PATCH reached server");
    rt.update(|s, tx| {
        launcher::remove_recent(s, "/Users/alice/work/gamma", tx);
    });
    gate_tx.send(()).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        rt.update(|s, tx| {
            launcher::poll(s, tx);
        });
        let settled = {
            let l = rt.state.screen.launcher().unwrap();
            l.custom_names.is_empty() && l.removed_recents.is_empty()
        };
        let count = patches.lock().unwrap().len();
        if settled && count >= 3 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let last_patch = patches.lock().unwrap().last().cloned().unwrap();
    let last_rows = last_patch["recentFolders"].as_array().unwrap();
    assert!(
        last_rows
            .iter()
            .all(|row| row["path"] != "/Users/alice/work/gamma"),
        "coalesced final PATCH must drop removed gamma"
    );
    assert_eq!(
        last_rows
            .iter()
            .find(|row| row["path"] == "/Users/alice/work/beta")
            .and_then(|row| row["projectName"].as_str()),
        Some("Beta V2"),
        "coalesced final PATCH must preserve beta rename"
    );

    // 4. HTTP 500 rejection rolls back optimistic custom_names and emits a settings error toast.
    fail_next.store(true, Ordering::SeqCst);
    launcher::rename_recent(&mut rt.state, "/Users/alice/work/beta", "Broken Rename");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let mut rolled_back = false;
        rt.update(|s, tx| {
            if launcher::poll(s, tx) && s.screen.launcher().unwrap().custom_names.is_empty() {
                rolled_back = true;
            }
        });
        if rolled_back {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let beta_after_fail = recent::collect_recent_entries(&rt.state)
        .into_iter()
        .find(|e| e.path == "/Users/alice/work/beta")
        .unwrap();
    assert_eq!(
        beta_after_fail.display_name, "Beta V2",
        "Rejected PATCH must roll back optimistic rename to last saved name"
    );
    assert!(
        rt.state
            .notifications
            .queued_messages()
            .iter()
            .any(|(cat, body)| {
                *cat == crate::shell::notifications::Category::Settings
                    && body == t("settings.preferenceSaveFailed")
            }),
        "Rejected PATCH must emit a settings failure notification"
    );
}

#[test]
fn home_view_fidelity_hero_card_headers_recents_alignment_and_version_pill() {
    crate::strings::with_locale("en", || {
        assert_eq!(
            recent::format_version_pill(&launcher::VersionMeta {
                server_version: Some("1.2.0-dev-abc".into()),
                ui_version: Some("1.2.0-dev-abc".into()),
                ui_source: Some("bundled".into()),
                ..Default::default()
            })
            .as_deref(),
            Some("App 1.2.0-dev-abc · UI 1.2.0-dev-abc (bundled)")
        );
        assert_eq!(
            recent::format_version_pill(&launcher::VersionMeta {
                server_version: Some("1.2.0".into()),
                ..Default::default()
            })
            .as_deref(),
            Some("App 1.2.0")
        );
        assert_eq!(
            recent::format_version_pill(&launcher::VersionMeta {
                ui_version: Some("1.2.0".into()),
                ..Default::default()
            })
            .as_deref(),
            Some("UI 1.2.0")
        );
        assert_eq!(
            recent::format_version_pill(&launcher::VersionMeta::default()),
            None
        );
    });

    for (locale_code, rtl) in [("en", false), ("he", true)] {
        crate::strings::with_locale(locale_code, || {
            let mut s = connected_home_state();
            settings::fixture_state(
                &mut s,
                serde_json::json!({
                    "locale": locale_code,
                    "recentFolders": [
                        { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 },
                        { "path": "D:\\cn-cargo\\android-native\\serve-profiles\\da8d385e-05cc-4e54-b2b5-b49adda07351\\projects\\synthetic", "lastAccessed": 4000 }
                    ]
                }),
            );
            s.screen.launcher_mut().unwrap().version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.0-dev-abc".into()),
                ui_version: Some("1.2.0-dev-abc".into()),
                ui_source: Some("bundled".into()),
                ..Default::default()
            });
            let mut rt = Runtime::new(s, crate::view, (1120.0, 800.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);

            let elements = rt.elements();
            let find_el = |key: &str| {
                elements
                    .iter()
                    .find(|n| n.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing element {key} in locale {locale_code}"))
            };

            // Large bold hero title taller than card headings.
            let hero_title = find_el("launcher-hero-title");
            let browse_title = find_el("launcher-browse-card-title");
            assert_eq!(hero_title.role, "heading");
            assert_eq!(hero_title.text.as_deref(), Some("CodeNomad"));
            assert!(
                hero_title.rect[3] >= 24.0 && hero_title.rect[3] > browse_title.rect[3],
                "hero title must be large (~28px): hero={:?} browse={:?}",
                hero_title.rect,
                browse_title.rect
            );

            // 4 bordered uniform-height hero link buttons in visual order.
            let link_keys = [
                "launcher-link-sponsor",
                "launcher-link-github",
                "launcher-link-stars",
                "launcher-link-discord",
            ];
            let links: Vec<_> = link_keys.iter().map(|k| find_el(k)).collect();
            assert_eq!(links.len(), 4);
            let h0 = links[0].rect[3];
            assert!(h0 >= 24.0, "hero link button height too small: {h0}");
            for link in &links {
                assert_eq!(link.role, "button");
                assert!(
                    (link.rect[3] - h0).abs() <= 0.5,
                    "hero link buttons must share uniform height: {:?}",
                    links.iter().map(|l| (&l.key, l.rect)).collect::<Vec<_>>()
                );
            }
            for pair in links.windows(2) {
                if rtl {
                    assert!(
                        pair[1].rect[0] + pair[1].rect[2] <= pair[0].rect[0] + 0.5,
                        "RTL hero links must not overlap: {:?} {:?}",
                        pair[0].rect,
                        pair[1].rect
                    );
                } else {
                    assert!(
                        pair[0].rect[0] + pair[0].rect[2] <= pair[1].rect[0] + 0.5,
                        "LTR hero links must not overlap: {:?} {:?}",
                        pair[0].rect,
                        pair[1].rect
                    );
                }
            }

            // Two-line card headers (count sits below title).
            for card in ["launcher-browse-card", "launcher-recent-card"] {
                let title = find_el(&format!("{card}-title"));
                let count = find_el(&format!("{card}-count"));
                assert!(
                    count.rect[1] >= title.rect[1] + title.rect[3] - 1.0,
                    "{card} count must sit below title: title={:?} count={:?}",
                    title.rect,
                    count.rect
                );
            }

            // Recent row line 2 shows localized source prefix, truncates long paths
            // without overflowing into the relative time, and aligns under name.
            let name = find_el("project-p-alpha-name");
            let meta = find_el("project-p-alpha-meta");
            let path = find_el("project-p-alpha-path");
            assert!(path.truncate, "recent path must enable end truncation");
            let expected_prefix = format!("{} ·", t("folderSelection.browseMenu.thisComputer"));
            let meta_prefix = format!("{}/", meta.path);
            assert!(
                elements.iter().any(|n| {
                    n.path.starts_with(&meta_prefix)
                        && n.text.as_deref() == Some(expected_prefix.as_str())
                }),
                "recent row alpha must show localized source prefix {expected_prefix:?} inside its meta row"
            );
            let long_path = "D:\\cn-cargo\\android-native\\serve-profiles\\da8d385e-05cc-4e54-b2b5-b49adda07351\\projects\\synthetic";
            let long_key = recent::recent_row_key(long_path);
            let long_meta = find_el(&format!("{long_key}-meta"));
            let long_path_el = find_el(&format!("{long_key}-path"));
            assert!(
                long_path_el.truncate,
                "long synthetic path must truncate instead of overflowing"
            );
            assert!(
                long_path_el.rect[0] >= long_meta.rect[0] - 0.5
                    && long_path_el.rect[0] + long_path_el.rect[2]
                        <= long_meta.rect[0] + long_meta.rect[2] + 0.5,
                "long path must stay inside its meta row bounds: path={:?} meta={:?}",
                long_path_el.rect,
                long_meta.rect
            );
            let long_meta_prefix = format!("{}/", long_meta.path);
            for sibling in elements
                .iter()
                .filter(|n| n.path.starts_with(&long_meta_prefix) && n.path != long_path_el.path)
            {
                let overlap_x = long_path_el.rect[0].max(sibling.rect[0])
                    < (long_path_el.rect[0] + long_path_el.rect[2])
                        .min(sibling.rect[0] + sibling.rect[2])
                        - 0.5;
                assert!(
                    !overlap_x,
                    "long path must not overlap sibling {:?}: path={:?} sibling={:?}",
                    sibling.text, long_path_el.rect, sibling.rect
                );
            }
            if rtl {
                let name_end = name.rect[0] + name.rect[2];
                let meta_end = meta.rect[0] + meta.rect[2];
                assert!(
                    (name_end - meta_end).abs() <= 1.5,
                    "RTL line 2 must align under project name: name={:?} meta={:?}",
                    name.rect,
                    meta.rect
                );
            } else {
                assert!(
                    (name.rect[0] - meta.rect[0]).abs() <= 1.5,
                    "LTR line 2 must align under project name: name={:?} meta={:?}",
                    name.rect,
                    meta.rect
                );
            }

            // Centered version pill at bottom of shell.
            let shell = find_el("launcher-home-shell");
            let pill = find_el("launcher-version-pill");
            let recent_card = find_el("launcher-recent-card");
            assert!(
                pill.rect[1] >= recent_card.rect[1] + recent_card.rect[3] - 1.0,
                "version pill must sit below cards: recent={:?} pill={:?}",
                recent_card.rect,
                pill.rect
            );
            assert!(
                pill.rect[1] + pill.rect[3] <= 800.0 + 1.0,
                "version pill must stay inside desktop viewport: pill={:?}",
                pill.rect
            );
            let pill_center = pill.rect[0] + pill.rect[2] * 0.5;
            let shell_center = shell.rect[0] + shell.rect[2] * 0.5;
            assert!(
                (pill_center - shell_center).abs() <= 2.0,
                "version pill must be centered: pill={:?} shell={:?}",
                pill.rect,
                shell.rect
            );
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_view_loads_meta_temporary_button_and_scrolls_20_recents_within_viewport() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-fidelity","apiContract":1,"serverVersion":"1.2.0-dev-test","capabilities":["temporary-workspaces"],"ui":{"version":"1.2.0-dev-test","source":"bundled"}}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let req = String::from_utf8_lossy(&buf);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("");
            let body = if path.starts_with("/api/meta") {
                meta
            } else {
                "{}"
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = crate::bounded(1);
    crate::platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "attest_server failed against mock loopback");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "attest_server timeout"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let mut recent_rows = Vec::new();
    for i in 0..20 {
        recent_rows.push(serde_json::json!({
            "path": format!("/Users/alice/work/project-{i:02}"),
            "lastAccessed": 100_000 - i * 1_000,
        }));
    }

    let build_state = || {
        let s = connected_home_state();
        let mut rt = Runtime::new(s, crate::view, (610.0, 1016.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            launcher::apply_connected(
                s,
                backend.clone(),
                Some(Vec::new()),
                "srv-fidelity".into(),
                None,
                tx,
            );
            workspace::new_tab(s, tx);
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            rt.update(|s, tx| {
                launcher::poll(s, tx);
            });
            if rt.state.screen.launcher().unwrap().version_meta.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            rt.state.screen.launcher().unwrap().version_meta.is_some(),
            "version_meta must load from /api/meta"
        );
        settings::fixture_state(
            &mut rt.state,
            serde_json::json!({ "locale": "en", "recentFolders": recent_rows }),
        );
        rt.state
    };

    struct ServerGuard {
        stop: Arc<AtomicBool>,
        addr: std::net::SocketAddr,
        handle: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for ServerGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = std::net::TcpStream::connect(self.addr);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }
    let _guard = ServerGuard {
        stop,
        addr,
        handle: Some(server),
    };
    crate::strings::with_locale("en", || {
        for (w, h) in [(610.0, 1016.0), (1120.0, 800.0)] {
            let mut rt = Runtime::new(build_state(), crate::view, (w, h), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);

            let elements = rt.elements();
            let find_el = |key: &str| {
                elements
                    .iter()
                    .find(|n| n.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key} at {w}x{h}"))
            };

            // Temporary tab button mounts when server advertises temporary-workspaces.
            let temp = find_el("new-temporary-tab");
            assert!(temp.rect[1] >= 0.0, "top bar pushed off top at {w}x{h}");

            // /api/meta populated version pill at bottom of viewport.
            let pill = find_el("launcher-version-pill");
            let pill_y_before = pill.rect[1];
            assert!(
                pill.rect[1] + pill.rect[3] <= h + 1.0,
                "version pill pushed off bottom at {w}x{h}: pill={:?}",
                pill.rect
            );
            let expected_pill = "App 1.2.0-dev-test · UI 1.2.0-dev-test (bundled)";
            assert!(
                elements
                    .iter()
                    .any(|n| n.text.as_deref() == Some(expected_pill)),
                "version pill must display /api/meta versions at {w}x{h}; texts={:?}",
                elements
                    .iter()
                    .filter_map(|n| n.text.as_deref())
                    .filter(|txt| txt.contains("1.2.0") || txt.contains("UI"))
                    .collect::<Vec<_>>()
            );

            // 20 recents scroll inside launcher-recent-card without moving the footer pill.
            let count = find_el("launcher-recent-card-count");
            assert_eq!(count.text.as_deref(), Some("20 items"));
            let card = find_el("launcher-recent-card");
            assert!(
                card.rect[1] + card.rect[3] <= pill.rect[1] + 1.0,
                "recent card overflowed into version pill at {w}x{h}: card={:?} pill={:?}",
                card.rect,
                pill.rect
            );
            let first_key = recent::recent_row_key("/Users/alice/work/project-00");
            let first_y_before = find_el(&first_key).rect[1];
            let cx = card.rect[0] + card.rect[2] * 0.5;
            let cy = card.rect[1] + card.rect[3] * 0.5;
            rt.wheel(cx, cy, -240.0);
            rt.frame(0.02);
            let elements_after = rt.elements();
            let first_y_after = elements_after
                .iter()
                .find(|n| n.key.as_deref() == Some(first_key.as_str()))
                .expect("first recent row after scroll")
                .rect[1];
            let pill_y_after = elements_after
                .iter()
                .find(|n| n.key.as_deref() == Some("launcher-version-pill"))
                .expect("version pill after scroll")
                .rect[1];
            assert!(
                first_y_after < first_y_before - 10.0,
                "recent list must scroll inside its card at {w}x{h}: before={first_y_before} after={first_y_after}"
            );
            assert!(
                (pill_y_after - pill_y_before).abs() <= 0.5,
                "version pill must stay pinned while recent list scrolls at {w}x{h}: before={pill_y_before} after={pill_y_after}"
            );
        }

        // Short stacked viewport: recent card keeps its minimum usable height and version pill stays below it without overlap.
        let mut short_rt = Runtime::new(
            build_state(),
            crate::view,
            (610.0, 480.0),
            Env::new(false, 1.0),
        );
        short_rt.frame(0.0);
        short_rt.frame(0.02);
        let short_els = short_rt.elements();
        let short_card = short_els
            .iter()
            .find(|n| n.key.as_deref() == Some("launcher-recent-card"))
            .expect("recent card at 610x480");
        let short_pill = short_els
            .iter()
            .find(|n| n.key.as_deref() == Some("launcher-version-pill"))
            .expect("version pill at 610x480");
        assert!(
            short_card.rect[3] >= 160.0 - 1.0,
            "recent card must keep minimum height on short viewports: {:?}",
            short_card.rect
        );
        assert!(
            short_pill.rect[1] >= short_card.rect[1] + short_card.rect[3] - 1.0,
            "version pill must not overlap recent card on short viewports: card={:?} pill={:?}",
            short_card.rect,
            short_pill.rect
        );
    });
}

#[test]
fn home_corner_actions_browse_server_add_square_open_badge_and_release_link() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-home-p10","apiContract":1,"serverVersion":"1.2.0-dev-abc","capabilities":["temporary-workspaces","workspace-clone"],"ui":{"version":"1.2.0-dev-abc","source":"bundled"},"update":{"version":"1.2.0-dev-xyz","url":"https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-xyz"}}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                meta.len(),
                meta
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = crate::bounded(1);
    crate::platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "attest_server failed against mock loopback");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "attest_server timeout"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    crate::strings::with_locale("fr", || {
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "fr",
                "recentFolders": [
                    { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 }
                ]
            }),
        );
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.0-dev-abc".into()),
                ui_version: Some("1.2.0-dev-abc".into()),
                ui_source: Some("bundled".into()),
                update: Some(launcher::UpdateOffer {
                    version: "1.2.0-dev-xyz".into(),
                    url: "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-xyz"
                        .into(),
                }),
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(true),
                saved_profile_open: true,
                local_request: Some(true),
                ..Default::default()
            });
        }
        let mut rt = Runtime::new(s, crate::view, (1400.0, 900.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        let elements = rt.elements();
        let find_el = |key: &str| {
            elements
                .iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
        };

        // The actions take their own row above the centred hero.
        let shell = find_el("launcher-home-shell");
        let temp = find_el("new-temporary-tab");
        let clone = find_el(launcher::clone::CLONE_BUTTON_KEY);
        assert!(
            clone.rect[0] < shell.rect[0] && (clone.rect[0] - 24.0).abs() <= 2.0,
            "Clone button must anchor at the left edge: clone={:?} shell={:?}",
            clone.rect,
            shell.rect
        );
        assert!(
            temp.rect[0] + temp.rect[2] > shell.rect[0] + shell.rect[2]
                && temp.rect[0] + temp.rect[2] <= 1400.0 - 20.0,
            "Temporary tab button must anchor at right corner: temp={:?} shell={:?}",
            temp.rect,
            shell.rect
        );
        assert!(
            (temp.rect[1] - clone.rect[1]).abs() <= 1.0
                && temp.rect[1] + temp.rect[3] < shell.rect[1],
            "corner actions must sit above the logo: temp={:?} clone={:?} shell={:?}",
            temp.rect,
            clone.rect,
            shell.rect
        );
        assert!(
            temp.rect[3] == clone.rect[3] && temp.rect[3] >= 30.0,
            "corner actions must use regular buttons: temp={:?} clone={:?}",
            temp.rect,
            clone.rect
        );

        let address = find_el(launcher::server_add::INPUT_KEY).rect;
        let search = find_el("recent-filter").rect;
        assert!(rt.find("folder-path").is_none());
        assert!(rt.find("open-folder").is_none());
        assert!(
            (address[1] - search[1]).abs() <= 1.0 && (address[3] - search[3]).abs() <= 1.0,
            "address and search must align: {address:?} {search:?}"
        );
        assert!(address[1] + address[3] <= find_el("browse").rect[1]);
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Adresse ou lien du serveur"),
            "server add input must expose localized placeholder/label"
        );

        // Validation: invalid address shows error, credentials clears input.
        rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().server_add.input = rune::TextEdit::new("not-a-url");
            launcher::server_add::submit(s, tx);
        });
        rt.frame(0.02);
        let a11y = rt.accessibility_json().to_string();
        assert!(
            a11y.contains("Saisissez une adresse http(s)"),
            "invalid server address must surface localized error: {a11y}"
        );
        rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().server_add.input =
                rune::TextEdit::new("https://user:pass@example.com");
            launcher::server_add::submit(s, tx);
        });
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .server_add
                .input
                .text
                .is_empty(),
            "URL carrying credentials must be cleared"
        );

        // Square OPEN badge and 12.5px semibold column title.
        let badge_key = recent::open_badge_key("/Users/alice/work/alpha");
        let badge = find_el(&badge_key);
        assert_eq!(
            badge.radius, 0.0,
            "OPEN badge must have square corners: {:?}",
            badge.radius
        );
        let browse_title = find_el("launcher-browse-card-title");
        assert!(
            browse_title.rect[3] <= 18.0,
            "column heading must be compact 12.5px, not 15-16px: {:?}",
            browse_title.rect
        );

        // Version pill includes App, UI (bundled), and View release link.
        let release_link = find_el("launcher-version-release-link");
        assert_eq!(release_link.role, "link");
        assert_eq!(release_link.label.as_deref(), Some("Voir la release"));
        assert!(
            elements.iter().any(|n| {
                n.text.as_deref() == Some("Appli 1.2.0-dev-abc · UI 1.2.0-dev-abc (bundled)")
            }),
            "full version pill must render App and UI (bundled)"
        );

        let wide_logo_top = find_el("launcher-hero-logo").rect[1];
        rt.set_viewport((720.0, 900.0), 1.0);
        rt.frame(1.0);
        let narrow_logo = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("launcher-hero-logo"))
            .unwrap();
        assert!((narrow_logo.rect[1] - wide_logo_top).abs() <= 1.0);

        // On a short >=768px viewport, corner actions scroll with the Home container
        // instead of floating fixed over the cards.
        let many_recents: Vec<_> = (0..18)
            .map(|i| {
                serde_json::json!({
                    "path": format!("/Users/alice/work/project-{i:02}"),
                    "lastAccessed": 10000 - i
                })
            })
            .collect();
        settings::fixture_state(
            &mut rt.state,
            serde_json::json!({
                "locale": "fr",
                "recentFolders": many_recents,
            }),
        );
        rt.set_viewport((860.0, 460.0), 1.0);
        rt.frame(0.0);
        rt.frame(0.02);
        let temp_before_y = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("new-temporary-tab"))
            .expect("temporary button before scroll")
            .rect[1];
        let clone_before_y = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(launcher::clone::CLONE_BUTTON_KEY))
            .expect("clone button before scroll")
            .rect[1];
        for _ in 0..5 {
            rt.wheel(430.0, 260.0, -240.0);
            rt.frame(1.0 / 60.0);
        }
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        let temp_after_y = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("new-temporary-tab"))
            .expect("temporary button after scroll")
            .rect[1];
        let clone_after_y = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(launcher::clone::CLONE_BUTTON_KEY))
            .expect("clone button after scroll")
            .rect[1];
        assert!(
            temp_after_y < temp_before_y - 20.0 && clone_after_y < clone_before_y - 20.0,
            "corner actions must scroll upward with Home content: temp {temp_before_y}->{temp_after_y}, clone {clone_before_y}->{clone_after_y}"
        );
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn server_add_blocks_pairing_without_secret_entry_and_reconnect_rearms_meta() {
    crate::strings::with_locale("fr", || {
        let mut s = connected_home_state();
        settings::fixture_state(&mut s, serde_json::json!({ "locale": "fr" }));
        let backend = s.screen.launcher().unwrap().connection.clone().unwrap();
        if let Some(l) = s.screen.launcher_mut() {
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.0-dev-a".into()),
                update_feed: Some("preview".into()),
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(false),
                ..Default::default()
            });
        }
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        // Pairing link is blocked and cleared when secretEntryAllowed is false.
        rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().server_add.input =
                rune::TextEdit::new("https://remote.example/remote-pair#super-secret-code");
            launcher::server_add::submit(s, tx);
        });
        rt.frame(0.02);
        let launcher_state = rt.state.screen.launcher().unwrap();
        assert!(
            launcher_state.server_add.input.text.is_empty(),
            "pairing link must be cleared immediately when secretEntryAllowed is false"
        );
        assert!(
            !launcher_state.server_add.is_busy_for_test(),
            "blocked pairing link must never start a network request"
        );
        let a11y = rt.accessibility_json().to_string();
        assert!(
            a11y.contains("Utilisez HTTPS ou le Contrôle à distance pour saisir des identifiants."),
            "secretEntryForbidden error must be announced: {a11y}"
        );
        assert!(
            rt.elements().iter().any(|el| el.role == "alert"),
            "error banner must expose alert role"
        );

        // Reconnecting / re-authenticating on the same connection re-arms meta_flight for the new generation.
        rt.update(|s, tx| {
            launcher::apply_connected_for_test(s, backend.clone(), "srv-local".into(), tx);
        });
        let l = rt.state.screen.launcher().unwrap();
        assert_eq!(
            launcher::meta::flight_generation(&rt.state),
            Some(l.connection_generation),
            "reconnect with existing version_meta must re-arm meta_flight with the current generation"
        );
    });
}

#[test]
fn home_browse_separates_sidecar_settings_from_sources_and_keeps_column_headers() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-sidecars","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars"],"ui":{"version":"1.2.0-dev","source":"bundled"}}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                meta.len(),
                meta
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = crate::bounded(1);
    crate::platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "attest_server failed against mock loopback");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "attest_server timeout"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    crate::strings::with_locale("fr", || {
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({ "locale": "fr", "sidecarRecents": {"remote-proxy": 1} }),
        );
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::seed_sidecars_for_test(
            &mut s,
            vec![codenomad_client::sidecars::SideCar {
                id: "remote-proxy".into(),
                name: "Remote Proxy".into(),
                port: 8443,
                insecure: false,
                prefix_mode: codenomad_client::sidecars::PrefixMode::Strip,
                status: codenomad_client::sidecars::SideCarStatus::Stopped,
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            }],
        );

        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        let elements = rt.elements();

        // Only machines contribute to the Browse count.
        assert!(rt.find("recent-sidecar-remote-proxy").is_some());
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("launcher-browse-sidecars")),
            "SideCars settings shortcut must render in Browse root"
        );
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-sidecar-remote-proxy")),
            "SideCar rows must not render flat in Browse root"
        );
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("sidecars-catalog-add")),
            "+ Nouveau SideCar row must not render flat in Browse root"
        );
        let browse_count = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("launcher-browse-card-count"))
            .expect("browse count");
        assert_eq!(
            browse_count.text.as_deref(),
            Some("1 élément"),
            "the SideCars footer is not a machine"
        );

        // Home column headers are >= 50px tall.
        let browse_card = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("launcher-browse-card"))
            .expect("browse card");
        let this_computer = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("browse"))
            .expect("this computer row");
        let header_height = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("launcher-browse-card-header"))
            .unwrap()
            .rect[3];
        assert!(
            header_height >= 50.0,
            "Home column header must be >= 50px, got {header_height}"
        );

        let (x, y) = rt.find(launcher::server_add::INPUT_KEY).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(rt.state.screen.launcher().unwrap().server_add.input.focused);

        let separator = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sidecars-separator"))
            .unwrap();
        let sidecars = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("launcher-browse-sidecars"))
            .unwrap();
        assert!(separator.rect[1] >= this_computer.rect[1] + this_computer.rect[3]);
        assert!(separator.rect[1] + separator.rect[3] <= sidecars.rect[1]);
        assert!(
            (sidecars.rect[1] + sidecars.rect[3] - browse_card.rect[1] - browse_card.rect[3]).abs()
                <= 2.0
        );

        rt.update(|s, tx| {
            s.screen.launcher_mut().unwrap().authentication_required = true;
            launcher::poll(s, tx);
            tx.instant();
        });
        rt.frame(0.02);
        let auth_els = rt.elements();
        assert!(rt.find("recent-sidecar-remote-proxy").is_none());
        assert!(
            auth_els
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-browse-sidecars")),
            "SideCars settings shortcut must not render while authentication_required is true"
        );
        assert!(
            auth_els
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-sidecar-remote-proxy")),
            "SideCar rows must not render while authentication_required is true"
        );
        assert!(
            auth_els
                .iter()
                .all(|el| el.key.as_deref() != Some("sidecars-catalog-add")),
            "+ Nouveau SideCar must not render while authentication_required is true"
        );
        assert!(
            settings::sidecars_snapshot(&rt.state).is_empty(),
            "stale SideCars must be cleared when authentication_required becomes true"
        );
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn home_source_names_this_remote_or_paired_computer_and_keeps_remote_folders_off_the_local_picker()
{
    crate::strings::with_locale("en", || {
        let render = |mut s: State| {
            let path = "/Users/alice/work/alpha";
            let stale = "/other-device";
            let key = launcher::device_tabs::key("", "srv-1", stale, false);
            settings::fixture_state(
                &mut s,
                serde_json::json!({
                    "locale": "en",
                    "recentFolders": [{ "path": path, "lastAccessed": 5000 }],
                    "deviceTabs": {"mobile": {"rows": {(key.clone()): {
                        "key": key, "profile": "", "server": "srv-1", "path": stale,
                        "sidecar": false, "time": 5000
                    }}}}
                }),
            );
            if s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_none() && launcher::remote_host(l))
            {
                // This fixture has no device-tabs capability. Only this client's opens are visible.
                assert!(recent::collect_recent_entries(&s).is_empty());
                launcher::menus::remember_recent(&mut s, path, 5000);
                assert_eq!(recent::collect_recent_entries(&s).len(), 1);
            }
            let mut rt = Runtime::new(s, crate::view, (1120.0, 800.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);
            rt.elements()
        };
        let check = |s: State, label: &str, other: &[&str]| {
            let els = render(s);
            let browse = els
                .iter()
                .find(|el| el.key.as_deref() == Some("browse"))
                .expect("browse row");
            assert_eq!(browse.label.as_deref(), Some(label));
            let prefix = format!("{label} ·");
            assert!(
                els.iter()
                    .any(|el| el.text.as_deref() == Some(prefix.as_str())),
                "recent row must show source prefix {prefix:?}"
            );
            assert!(
                els.iter()
                    .any(|el| el.role == "img" && el.label.as_deref() == Some(label)),
                "recent header must show the {label:?} source indicator"
            );
            for other in other {
                assert!(
                    els.iter().all(|el| el.label.as_deref() != Some(*other)
                        && el.text.as_deref() != Some(format!("{other} ·").as_str())),
                    "{other:?} must not appear alongside {label:?}"
                );
            }
        };
        let this_computer = t("folderSelection.browseMenu.thisComputer");
        let remote_computer = t("folderSelection.browseMenu.remoteComputer");
        let paired_computer = t("folderSelection.browseMenu.pairedComputer");

        // Desktop loopback keeps "This computer" and this machine's folder picker.
        let local = connected_home_state();
        assert_eq!(
            launcher::local_picker(&local),
            crate::platform::folder_picker_available()
        );
        check(local, this_computer, &[remote_computer, paired_computer]);

        // A server reached from elsewhere: before its metadata (non-loopback address) and
        // once it reports localRequest: false.
        let mut remote = connected_home_state();
        if let Some(l) = remote.screen.launcher_mut() {
            l.connection = Some(
                crate::backend::Backend::unauthenticated("https://workstation.example:9898/")
                    .unwrap(),
            );
        }
        assert!(!launcher::local_picker(&remote));
        check(remote, remote_computer, &[this_computer, paired_computer]);
        let mut remote = connected_home_state();
        if let Some(l) = remote.screen.launcher_mut() {
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.1".into()),
                local_request: Some(false),
                ..Default::default()
            });
        }
        assert!(!launcher::local_picker(&remote));
        check(remote, remote_computer, &[this_computer, paired_computer]);

        // A server that reports no localRequest keeps the address check.
        let mut remote = connected_home_state();
        if let Some(l) = remote.screen.launcher_mut() {
            l.connection = Some(
                crate::backend::Backend::unauthenticated("https://workstation.example:9898/")
                    .unwrap(),
            );
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.1".into()),
                ..Default::default()
            });
        }
        assert!(!launcher::local_picker(&remote));

        // A saved server profile, reached through a local relay address, keeps its name.
        let mut saved = connected_home_state();
        if let Some(l) = saved.screen.launcher_mut() {
            l.saved_server = Some(launcher::saved_server::Selection::fixture_connected(
                codenomad_client::settings::servers::RemoteServerProfile {
                    id: "saved-b".into(),
                    name: "Saved B".into(),
                    base_url: "https://saved-b.example:9898".into(),
                    skip_tls_verify: false,
                    tls_pin: None,
                    ssh: None,
                    extra: Default::default(),
                },
                holding_backend(),
                "srv-saved-b".into(),
            ));
        }
        assert!(!launcher::local_picker(&saved));
        let saved_els = render(saved);
        assert!(
            saved_els
                .iter()
                .any(|el| el.key.as_deref() == Some("browse")),
            "permanent Sources list keeps This computer visible while a saved server is selected"
        );
        assert_eq!(
            saved_els
                .iter()
                .find(|el| el.key.as_deref() == Some("saved-server-info"))
                .and_then(|el| el.label.as_deref()),
            Some("Saved B")
        );

        // A paired device names the computer it remote-controls.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut paired = connected_home_state();
            if let Some(l) = paired.screen.launcher_mut() {
                l.connection = Some(
                    crate::backend::Backend::connect_with_device_cookie(
                        "https://studio.tailnet.ts.net",
                        "0123456789abcdef0123456789abcdef",
                    )
                    .unwrap(),
                );
                l.saved_pairing_origin = Some("https://studio.tailnet.ts.net".into());
            }
            assert!(!launcher::local_picker(&paired));
            check(paired, paired_computer, &[this_computer, remote_computer]);
        }
    });
}

#[test]
fn home_stacked_compact_browse_leaves_room_for_scrollable_recents_and_wide_panels_match_height() {
    crate::strings::with_locale("en", || {
        let recents: Vec<_> = (0..20)
            .map(|i| {
                serde_json::json!({
                    "path": format!("/Users/alice/work/project-{i:02}"),
                    "lastAccessed": 100_000 - i * 1_000,
                })
            })
            .collect();
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": recents,
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1280.0, 850.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        let rect_of = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };

        let mut narrow_recent_h = 0.0_f32;
        let mut compact_browse_h = 0.0_f32;
        for (width, height) in [
            (1280.0, 850.0),
            (390.0, 850.0),
            (390.0, 1319.0),
            (390.0, 620.0),
            (639.0, 620.0),
            (640.0, 620.0),
            (1280.0, 850.0),
        ] {
            rt.set_viewport((width, height), 1.0);
            rt.frame(0.02);
            rt.frame(0.02);
            let first = rect_of(&rt, "launcher-browse-card");
            let second = rect_of(&rt, "launcher-recent-card");
            assert!(
                second[3] >= 256.0 - 1.0,
                "recent card must stay >= 256 at {width}x{height}: {second:?}"
            );
            if width < 640.0 {
                assert!(
                    first[1] + first[3] < second[1],
                    "stacked panels must sit vertically at {width}x{height}: first={first:?} second={second:?}"
                );
                assert!(
                    first[3] < 256.0,
                    "short stacked Browse must stay compact at {width}x{height}: {first:?}"
                );
                assert!(
                    second[3] <= height - first[3] + 1.0,
                    "stacked Recent must stay bounded to viewport minus Browse at {width}x{height}: first={first:?} second={second:?}"
                );
                if (height - 850.0).abs() < 0.5 {
                    narrow_recent_h = second[3];
                    compact_browse_h = first[3];
                }
                assert!(
                    (first[3] - compact_browse_h).abs() <= 1.0,
                    "compact stacked Browse height must not expand with viewport at {width}x{height}: got={} expected={compact_browse_h}",
                    first[3]
                );
                if (height - 1319.0).abs() < 0.5 {
                    assert!(
                        second[3] > narrow_recent_h + 100.0,
                        "stacked Recent must grow with available height: 850->{narrow_recent_h}, 1319->{}",
                        second[3]
                    );
                }
                if (height - 620.0).abs() < 0.5 {
                    assert!(
                        second[3] < narrow_recent_h,
                        "stacked Recent must shrink back at {width}x620 after 1319: 850->{narrow_recent_h}, 620->{}",
                        second[3]
                    );
                }
            } else {
                assert!(
                    (first[3] - second[3]).abs() <= 1.0,
                    "wide side-by-side panels must have equal height at {width}x{height}: first={first:?} second={second:?}"
                );
                assert!(
                    (first[1] - second[1]).abs() <= 1.0 && first[0] + first[2] < second[0],
                    "wide panels must sit side-by-side at {width}x{height}: first={first:?} second={second:?}"
                );
            }
        }

        // Returning to 390x850 restores narrow_recent_h, and showing a status banner shrinks Recent cleanly.
        rt.set_viewport((390.0, 850.0), 1.0);
        rt.frame(0.02);
        rt.frame(0.02);
        let recent_restored = rect_of(&rt, "launcher-recent-card")[3];
        assert!(
            (recent_restored - narrow_recent_h).abs() <= 1.0,
            "returning to 390x850 must restore Recent height: initial={narrow_recent_h} restored={recent_restored}"
        );
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.error = Some("remoteBrowse.unreachable");
            }
        });
        rt.frame(0.02);
        rt.frame(0.02);
        let recent_with_status = rect_of(&rt, "launcher-recent-card")[3];
        assert!(
            recent_with_status < narrow_recent_h - 10.0,
            "status banner in stacked mode must shrink Recent instead of ratcheting: without={narrow_recent_h} with={recent_with_status}"
        );
    });
}

#[test]
fn home_stacked_recents_collapse_to_content_for_empty_or_short_lists() {
    crate::strings::with_locale("en", || {
        let mut heights = Vec::new();
        for count in [0usize, 1, 2] {
            let recents: Vec<_> = (0..count)
                .map(|i| {
                    serde_json::json!({
                        "path": format!("/Users/alice/work/project-{i:02}"),
                        "lastAccessed": 100_000 - i * 1_000,
                    })
                })
                .collect();
            let mut s = connected_home_state();
            if let Some(l) = s.screen.launcher_mut() {
                l.projects.clear();
            }
            settings::fixture_state(
                &mut s,
                serde_json::json!({
                    "locale": "en",
                    "recentFolders": recents,
                }),
            );
            let mut rt = Runtime::new(s, crate::view, (390.0, 850.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);
            let els = rt.elements();
            let browse = els
                .iter()
                .find(|n| n.key.as_deref() == Some("launcher-browse-card"))
                .expect("browse card");
            let recent = els
                .iter()
                .find(|n| n.key.as_deref() == Some("launcher-recent-card"))
                .expect("recent card");
            let recent_height = |key| {
                els.iter()
                    .find(|n| n.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key}"))
                    .rect[3]
            };
            let viewport_height = recent_height("launcher-recent-card-scroll");
            let content_height = recent_height("launcher-recent-card-content");
            assert!(
                browse.rect[3] < 256.0,
                "short Browse should stay compact for count={count}: {:?}",
                browse.rect
            );
            assert!(
                (viewport_height - content_height).abs() <= 1.0,
                "short stacked Recent viewport must fit its filter and rows for count={count}: viewport={viewport_height}, content={content_height}"
            );
            heights.push(recent.rect[3]);
        }
        assert!(
            heights[1] > heights[0] && heights[2] > heights[1] + 20.0,
            "stacked Recent height must grow monotonically for 0, 1, 2 rows: {heights:?}"
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn start_stacked_sidecar_probe_server() -> (
    crate::backend::Backend,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::net::SocketAddr,
    std::thread::JoinHandle<()>,
) {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let probes = Arc::new(AtomicUsize::new(0));
    let stop_flag = stop.clone();
    let probe_count = probes.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-stacked-1706","apiContract":1,"serverVersion":"1.2.0-dev","capabilities":["sidecars","saved-profile-open"],"serversUsable":true,"serversManageable":true,"secretEntryAllowed":true,"ui":{"version":"1.2.0-dev","source":"bundled"}}"#;
        let probe_err = r#"{"error":"unreachable","code":"unreachable"}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let req = String::from_utf8_lossy(&buf);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("");
            let (status, body) = if path.starts_with("/api/remote-servers/probe") {
                probe_count.fetch_add(1, Ordering::SeqCst);
                ("502 Bad Gateway", probe_err)
            } else if path.starts_with("/api/meta") {
                ("200 OK", meta)
            } else {
                ("200 OK", "{}")
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = crate::bounded(1);
    crate::platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "attest_server failed against mock loopback");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "attest_server timeout"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    (backend, probes, stop, addr, server)
}

#[cfg(not(target_arch = "wasm32"))]
fn fixture_remote_servers_json(count: usize) -> Vec<serde_json::Value> {
    (0..count)
        .map(|i| {
            serde_json::json!({
                "id": format!("srv-{i}"),
                "name": format!("Server {i}"),
                "baseUrl": format!("https://srv-{i}.local:9899"),
                "skipTlsVerify": false,
            })
        })
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_stacked_tall_browse_bounds_and_scrolls_internally() {
    use std::sync::atomic::Ordering;
    let (backend, _probes, stop, addr, server) = start_stacked_sidecar_probe_server();
    crate::strings::with_locale("en", || {
        let recents: Vec<_> = (0..20)
            .map(|i| {
                serde_json::json!({
                    "path": format!("/Users/alice/work/project-{i:02}"),
                    "lastAccessed": 100_000 - i * 1_000,
                })
            })
            .collect();
        let ten_servers = fixture_remote_servers_json(10);
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-stacked-1706".into());
            l.projects.clear();
            l.version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(true),
                saved_profile_open: true,
                local_request: Some(true),
                ..Default::default()
            });
        }
        settings::fixture_config(
            &mut s,
            &format!("http://{addr}/"),
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": recents,
                "remoteServers": ten_servers,
            }),
        );

        let mut rt = Runtime::new(s, crate::view, (390.0, 850.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        let rect_of = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|n| n.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };

        let browse = rect_of(&rt, "launcher-browse-card");
        let recent = rect_of(&rt, "launcher-recent-card");
        assert!(
            (browse[3] - recent[3]).abs() <= 1.0 && browse[3] < 450.0,
            "tall Browse and tall Recent must share viewport-bounded height equally: browse={browse:?} recent={recent:?}"
        );
        let add_row_before = rect_of(&rt, "launcher-server-add-row");
        let sidecars_before = rect_of(&rt, "launcher-browse-sidecars");
        let scroll = rect_of(&rt, "launcher-browse-card-scroll");
        assert!(add_row_before[1] + add_row_before[3] <= scroll[1]);
        assert!(scroll[1] + scroll[3] <= sidecars_before[1]);
        let first_row_before = rect_of(&rt, "browse");
        rt.wheel(
            scroll[0] + scroll[2] * 0.5,
            scroll[1] + scroll[3] * 0.5,
            -200.0,
        );
        rt.frame(0.02);
        let add_row_after = rect_of(&rt, "launcher-server-add-row");
        let first_row_after = rect_of(&rt, "browse");
        assert!(
            first_row_after[1] < first_row_before[1] - 10.0,
            "tall stacked Browse must scroll internally: before={first_row_before:?} after={first_row_after:?}"
        );
        assert!(
            (add_row_after[1] - add_row_before[1]).abs() <= 0.5,
            "server address must stay pinned while Browse scrolls: before={add_row_before:?} after={add_row_after:?}"
        );
        assert_eq!(rect_of(&rt, "launcher-browse-sidecars"), sidecars_before);

        // When Recent is empty, tall Browse claims the extra space while remaining bounded.
        let servers_again = fixture_remote_servers_json(10);
        rt.update(move |s, _| {
            settings::fixture_state(
                s,
                serde_json::json!({
                    "locale": "en",
                    "recentFolders": [],
                    "remoteServers": servers_again,
                }),
            );
        });
        rt.frame(0.02);
        let browse_more_room = rect_of(&rt, "launcher-browse-card");
        let recent_empty = rect_of(&rt, "launcher-recent-card");
        assert!(
            recent_empty[3] < 256.0,
            "empty Recent stays compact: {recent_empty:?}"
        );
        assert!(
            browse_more_room[3] > browse[3] + 50.0
                && browse_more_room[1] + browse_more_room[3] < recent_empty[1],
            "tall Browse uses space left by compact Recent without overlapping it: browse={browse_more_room:?} recent={recent_empty:?}"
        );
    });
    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_stacked_server_add_submit_press_holds_browse_height_for_mouse_and_touch() {
    use std::sync::atomic::Ordering;
    let (backend, probes, stop, addr, server) = start_stacked_sidecar_probe_server();
    let twenty_recents: Vec<_> = (0..20)
        .map(|i| {
            serde_json::json!({
                "path": format!("/Users/alice/work/project-{i:02}"),
                "lastAccessed": 100_000 - i * 1_000,
            })
        })
        .collect();
    let ten_servers = fixture_remote_servers_json(10);

    crate::strings::with_locale("en", || {
        for (delayed_recents, touch) in [(true, false), (false, false), (true, true), (false, true)]
        {
            let before_probes = probes.load(Ordering::SeqCst);
            let mut s = connected_home_state();
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(backend.clone());
                l.server_id = Some("srv-stacked-1706".into());
                l.projects.clear();
                l.version_meta = Some(launcher::VersionMeta {
                    servers_usable: Some(true),
                    servers_manageable: Some(true),
                    secret_entry_allowed: Some(true),
                    saved_profile_open: true,
                    local_request: Some(true),
                    ..Default::default()
                });
                l.server_add.input = rune::TextEdit::new("https://new-server.example");
            }
            settings::fixture_config(
                &mut s,
                &format!("http://{addr}/"),
                serde_json::json!({ "locale": "en", "multiBackend": true }),
            );
            if delayed_recents {
                settings::fixture_state(
                    &mut s,
                    serde_json::json!({
                        "locale": "en",
                        "recentFolders": [],
                        "remoteServers": ten_servers,
                    }),
                );
            } else {
                settings::fixture_state(
                    &mut s,
                    serde_json::json!({
                        "locale": "en",
                        "recentFolders": twenty_recents,
                        "remoteServers": [],
                    }),
                );
            }

            let mut rt = Runtime::new(s, crate::view, (390.0, 850.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);

            let rect_of = |rt: &Runtime<State>, key: &str| {
                rt.elements()
                    .into_iter()
                    .find(|n| n.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key}"))
                    .rect
            };

            let browse_before = rect_of(&rt, "launcher-browse-card");
            let submit_before = rect_of(&rt, launcher::server_add::SUBMIT_KEY);
            let px = submit_before[0] + submit_before[2] * 0.5;
            let py = submit_before[1] + submit_before[3] * 0.5;

            if touch {
                rt.touch(1, rune::TouchPhase::Started, px, py, 0.1);
            } else {
                rt.pointer_move(px, py);
                rt.pointer_down(px, py);
            }
            rt.frame(0.02);
            assert!(
                rt.state
                    .screen
                    .launcher()
                    .unwrap()
                    .server_add
                    .browse_height_hold()
                    .is_some(),
                "pointer press on Submit must lock stacked Browse height (delayed_recents={delayed_recents}, touch={touch})"
            );

            // Async rows arrive while the pointer is still held down on Submit.
            let arrived_key = if delayed_recents {
                let recents = twenty_recents.clone();
                let servers = ten_servers.clone();
                rt.update(move |s, _| {
                    settings::fixture_state(
                        s,
                        serde_json::json!({
                            "locale": "en",
                            "recentFolders": recents,
                            "remoteServers": servers,
                        }),
                    );
                });
                recent::recent_row_key("/Users/alice/work/project-19")
            } else {
                let recents = twenty_recents.clone();
                let servers = ten_servers.clone();
                rt.update(move |s, _| {
                    settings::fixture_state(
                        s,
                        serde_json::json!({
                            "locale": "en",
                            "recentFolders": recents,
                            "remoteServers": servers,
                        }),
                    );
                });
                "launcher-saved-server-srv-9".to_owned()
            };
            rt.frame(0.02);
            rt.frame(0.02);
            assert!(
                rt.elements()
                    .iter()
                    .any(|n| n.key.as_deref() == Some(arrived_key.as_str())),
                "delayed rows must have rendered while pointer was held (delayed_recents={delayed_recents}, touch={touch})"
            );

            let browse_during = rect_of(&rt, "launcher-browse-card");
            let submit_during = rect_of(&rt, launcher::server_add::SUBMIT_KEY);
            assert!(
                (browse_during[3] - browse_before[3]).abs() <= 0.5,
                "Browse height must stay locked during submit press (delayed_recents={delayed_recents}, touch={touch}): before={browse_before:?} during={browse_during:?}"
            );
            assert!(
                px >= submit_during[0]
                    && px <= submit_during[0] + submit_during[2]
                    && py >= submit_during[1]
                    && py <= submit_during[1] + submit_during[3],
                "Submit button must stay under the held pointer (delayed_recents={delayed_recents}, touch={touch}): point=({px},{py}) rect={submit_during:?}"
            );

            if touch {
                rt.touch(1, rune::TouchPhase::Ended, px, py, 0.15);
            } else {
                rt.pointer_up(px, py);
            }
            rt.frame(0.02);

            assert!(
                rt.state
                    .screen
                    .launcher()
                    .unwrap()
                    .server_add
                    .browse_height_hold()
                    .is_none(),
                "releasing pointer must clear Browse height lock (delayed_recents={delayed_recents}, touch={touch})"
            );

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                rt.update(|s, tx| {
                    launcher::poll(s, tx);
                });
                rt.frame(0.02);
                if probes.load(Ordering::SeqCst) > before_probes
                    && rt.elements().iter().any(|el| el.role == "alert")
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(
                probes.load(Ordering::SeqCst),
                before_probes + 1,
                "submit click must fire exactly once (delayed_recents={delayed_recents}, touch={touch})"
            );
            let browse_after = rect_of(&rt, "launcher-browse-card");
            assert!(
                (browse_after[3] - browse_before[3]).abs() > 20.0,
                "after release Browse unlocks to its new bounded height (delayed_recents={delayed_recents}, touch={touch}): before={browse_before:?} after={browse_after:?}"
            );
        }

        // Cancelled pointer press releases the height lock without submitting.
        let before_probes = probes.load(Ordering::SeqCst);
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-stacked-1706".into());
            l.projects.clear();
            l.version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(true),
                saved_profile_open: true,
                local_request: Some(true),
                ..Default::default()
            });
            l.server_add.input = rune::TextEdit::new("https://new-server.example");
        }
        settings::fixture_config(
            &mut s,
            &format!("http://{addr}/"),
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": [],
                "remoteServers": ten_servers,
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (390.0, 850.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);
        let submit = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some(launcher::server_add::SUBMIT_KEY))
            .expect("submit button")
            .rect;
        rt.pointer_down(submit[0] + submit[2] * 0.5, submit[1] + submit[3] * 0.5);
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .server_add
                .browse_height_hold()
                .is_some()
        );
        rt.cancel_pointer();
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .server_add
                .browse_height_hold()
                .is_none(),
            "cancelling pointer must release Browse height lock"
        );
        assert_eq!(probes.load(Ordering::SeqCst), before_probes);
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn home_browse_lists_saved_servers_between_this_computer_and_sidecars_and_opens_them() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let server = std::thread::spawn(move || {
        let meta = r#"{"serverId":"srv-browse","apiContract":1,"serverVersion":"1.2.0-dev","localRequest":true,"serversUsable":true,"serversManageable":true,"secretEntryAllowed":true,"capabilities":["sidecars","saved-profile-open"],"ui":{"version":"1.2.0-dev","source":"bundled"}}"#;
        while !stop_flag.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_flag.load(Ordering::SeqCst) {
                break;
            }
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.starts_with("GET /api/events") {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n: ok\n\n",
                );
                let _ = stream.flush();
                let stop_sse = stop_flag.clone();
                std::thread::spawn(move || {
                    while !stop_sse.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    drop(stream);
                });
                continue;
            }
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                meta.len(),
                meta
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    let attest = backend.clone();
    let (done_tx, done_rx) = crate::bounded(1);
    crate::platform::spawn(async move {
        let _ = done_tx.try_send(attest.attest_server().await.is_ok());
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Ok(ok) = done_rx.try_recv() {
            assert!(ok, "attest_server failed against mock loopback");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "attest_server timeout"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-browse".into());
            l.version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(false),
                saved_profile_open: true,
                local_request: Some(true),
                ..Default::default()
            });
        }
        settings::fixture_config(
            &mut s,
            &format!("http://{addr}/"),
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "remoteServers": [
                    {
                        "id": "srv-studio",
                        "name": "Studio",
                        "baseUrl": "https://studio.local:9899",
                        "skipTlsVerify": false
                    },
                    {
                        "id": "srv-unnamed",
                        "name": "",
                        "baseUrl": "https://build.local:9899",
                        "skipTlsVerify": false
                    }
                ]
            }),
        );
        settings::seed_sidecars_for_test(
            &mut s,
            vec![codenomad_client::sidecars::SideCar {
                id: "docs".into(),
                name: "Docs".into(),
                port: 3000,
                insecure: true,
                prefix_mode: codenomad_client::sidecars::PrefixMode::Strip,
                status: codenomad_client::sidecars::SideCarStatus::Stopped,
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            }],
        );

        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        let rect_of = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };
        let this_computer = rect_of(&rt, "browse");
        let studio = rect_of(&rt, "launcher-saved-server-srv-studio");
        let unnamed = rect_of(&rt, "launcher-saved-server-srv-unnamed");
        let sidecars_entry = rect_of(&rt, "launcher-browse-sidecars");
        assert!(
            this_computer[1] < studio[1]
                && studio[1] < unnamed[1]
                && unnamed[1] < sidecars_entry[1],
            "saved servers must render after This computer and before SideCars settings shortcut: browse={} studio={} unnamed={} sidecars={}",
            this_computer[1],
            studio[1],
            unnamed[1],
            sidecars_entry[1]
        );

        let a11y = rt.accessibility_json().to_string();
        assert!(
            a11y.contains("3 items"),
            "Browse count must include This computer + 2 saved servers: {a11y}"
        );
        assert!(
            a11y.contains("Open a project on Studio")
                && a11y.contains("Open a project on build.local"),
            "saved server rows must expose localized accessible labels and fallback display names: {a11y}"
        );

        // Clicking a saved server row selects it with host-policy allow_secrets=false while
        // keeping the permanent Sources list and server-add toolbar visible in Browse.
        let (sx, sy) = rt.find("launcher-saved-server-srv-studio").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.02);
        rt.frame(0.02);
        {
            let l = rt.state.screen.launcher().unwrap();
            let selected = l
                .saved_server
                .as_ref()
                .expect("clicking saved server row must select it");
            assert_eq!(selected.profile.id, "srv-studio");
            assert!(
                !selected.allows_secrets(),
                "allow_secrets must follow host policy (false when secret_entry_allowed is false)"
            );
        }
        assert!(
            rt.find("browse").is_some()
                && rt.find("launcher-saved-server-srv-studio").is_some()
                && rt.find("launcher-saved-server-srv-unnamed").is_some()
                && rt.find(launcher::server_add::INPUT_KEY).is_some(),
            "permanent Sources list and server-add toolbar must stay visible while a saved server is selected"
        );

        // Clicking This computer returns to local in 1 click.
        let (bx, by) = rt.find("browse").expect("This computer row");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.02);
        rt.frame(0.02);
        assert!(
            rt.state.screen.launcher().unwrap().saved_server.is_none(),
            "clicking This computer must clear saved_server selection"
        );
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_some()
                && rt.find("launcher-saved-server-srv-unnamed").is_some(),
            "Sources list must keep saved servers visible on local Home"
        );

        // With secret_entry_allowed=true, selecting passes allow_secrets=true.
        rt.update(|s, _| {
            if let Some(meta) = s.screen.launcher_mut().unwrap().version_meta.as_mut() {
                meta.secret_entry_allowed = Some(true);
            }
        });
        rt.frame(0.02);
        let (sx, sy) = rt.find("launcher-saved-server-srv-studio").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.02);
        rt.frame(0.02);
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .saved_server
                .as_ref()
                .unwrap()
                .allows_secrets(),
            "allow_secrets must be true when host policy allows secret entry"
        );
    });

    stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(addr);
    let _ = server.join();
}

#[test]
fn home_browse_gates_saved_servers_on_multi_backend_auth_and_host_policy() {
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "remoteServers": [
                    {
                        "id": "srv-studio",
                        "name": "Studio",
                        "baseUrl": "https://studio.local:9899",
                        "skipTlsVerify": false
                    }
                ]
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        // Before /api/meta resolves, even loopback HTTP and HTTPS loopback must withhold saved
        // servers and server-add controls so permissions are never guessed or frozen.
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none()
                && rt.find(launcher::server_add::INPUT_KEY).is_none(),
            "Browse must withhold saved servers and server-add before /api/meta resolves"
        );
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().connection =
                Some(crate::backend::Backend::unauthenticated("https://127.0.0.1:9899/").unwrap());
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none()
                && rt.find(launcher::server_add::INPUT_KEY).is_none(),
            "HTTPS loopback without /api/meta must never imply server permissions"
        );

        // Incomplete metadata (no localRequest / serversUsable / saved-profile-open) must not
        // admit saved servers or server-add controls.
        rt.update(|s, _| {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(holding_backend());
            l.version_meta = Some(launcher::VersionMeta {
                server_version: Some("1.2.0".into()),
                ..Default::default()
            });
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none()
                && rt.find(launcher::server_add::INPUT_KEY).is_none(),
            "incomplete metadata must not imply saved-server or management permissions"
        );

        // Verified host metadata without saved-profile-open hides saved-server rows even when
        // server management is enabled.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(true),
                saved_profile_open: false,
                local_request: Some(true),
                ..Default::default()
            });
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must stay hidden without verified saved-profile-open capability"
        );
        assert!(
            rt.find(launcher::server_add::INPUT_KEY).is_some(),
            "server-add still shows when host confirms serversManageable"
        );

        // Once authoritative metadata confirms serversUsable + saved-profile-open, Browse lists
        // the saved server and updates the count.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().version_meta =
                Some(launcher::VersionMeta::fixture_local_servers());
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_some(),
            "saved server shows once /api/meta confirms policy and saved-profile-open"
        );
        assert!(rt.accessibility_json().to_string().contains("2 items"));

        // Failed startup project list (backend present without server_id) hides saved-server rows
        // and rejects saved_server::select before any tab or connection side effects.
        let profile = settings::remote_servers_snapshot(&rt.state).remove(0);
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().server_id = None;
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must hide when home server_id is missing"
        );
        let tabs_before = rt.state.workspace.as_ref().unwrap().tab_count();
        let active_before = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        let conn_before = rt
            .state
            .screen
            .launcher()
            .unwrap()
            .connection
            .as_ref()
            .unwrap()
            .client_id
            .clone();
        rt.update(|s, tx| {
            // Switch to the open project tab first so a leaky server_browse_slot would switch tabs.
            crate::workspace::select(s, "tab-0", tx);
            let before_active = s.workspace.as_ref().unwrap().active_key().to_owned();
            assert!(
                !launcher::saved_server::select(s, profile.clone(), true, tx),
                "saved_server::select must reject selection without a restorable home server_id"
            );
            assert_eq!(s.workspace.as_ref().unwrap().active_key(), before_active);
            assert_eq!(s.workspace.as_ref().unwrap().tab_count(), tabs_before);
            let l = s.screen.launcher().unwrap();
            assert!(l.saved_server.is_none());
            assert_eq!(l.connection.as_ref().unwrap().client_id, conn_before);
            crate::workspace::select(s, &active_before, tx);
            assert!(
                !launcher::saved_server::restore(s, profile.clone(), "srv-remote".into(), true),
                "saved_server::restore must reject restore without a restorable home server_id"
            );
            let l = s.screen.launcher().unwrap();
            assert!(l.saved_server.is_none());
            assert_eq!(l.connection.as_ref().unwrap().client_id, conn_before);
            s.screen.launcher_mut().unwrap().server_id = Some("srv-1".into());
        });
        rt.frame(0.02);
        assert!(rt.find("launcher-saved-server-srv-studio").is_some());

        // multiBackend = false hides saved servers and the add toolbar.
        rt.update(|s, _| {
            settings::fixture_config_doc(
                s,
                serde_json::json!({ "settings": { "multiBackend": false } }),
            );
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must hide when multiBackend is disabled"
        );
        assert!(
            rt.find(launcher::server_add::INPUT_KEY).is_none(),
            "server-add toolbar must hide when multiBackend is disabled"
        );
        assert!(rt.accessibility_json().to_string().contains("1 item"));

        // Re-enable multiBackend, then deny servers_usable via version_meta.
        rt.update(|s, _| {
            settings::fixture_config_doc(
                s,
                serde_json::json!({ "settings": { "multiBackend": true } }),
            );
            s.screen.launcher_mut().unwrap().version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(false),
                servers_manageable: Some(false),
                secret_entry_allowed: Some(false),
                saved_profile_open: true,
                local_request: Some(false),
                ..Default::default()
            });
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must hide when host reports serversUsable=false"
        );

        // Authorized paired remote browser shows saved servers and server-add once /api/meta
        // confirms capabilities.
        rt.update(|s, _| {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(
                crate::backend::Backend::unauthenticated("https://remote.example:9899/").unwrap(),
            );
            l.version_meta = None;
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "remote host without /api/meta must not show saved servers prematurely"
        );
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().version_meta = Some(launcher::VersionMeta {
                servers_usable: Some(true),
                servers_manageable: Some(true),
                secret_entry_allowed: Some(true),
                saved_profile_open: true,
                local_request: Some(false),
                ..Default::default()
            });
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_some()
                && rt.find(launcher::server_add::INPUT_KEY).is_some(),
            "paired remote host must show saved servers and server-add once /api/meta allows them"
        );

        // authentication_required = true hides saved servers.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().authentication_required = true;
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio").is_none(),
            "saved servers must hide when authentication_required is true"
        );
    });
}

#[test]
fn saved_server_browse_stays_on_home_while_connecting_then_renders_inline_browser() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    let home_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let home_addr = home_listener.local_addr().unwrap();
    let home_stop = Arc::new(AtomicBool::new(false));
    let home_stop_bg = home_stop.clone();
    let home_server = std::thread::spawn(move || {
        while !home_stop_bg.load(Ordering::SeqCst) {
            if let Ok((stream, _)) = home_listener.accept() {
                if home_stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::spawn(move || {
                    let _hold = stream;
                    std::thread::sleep(Duration::from_secs(5));
                });
            }
        }
    });

    let fs_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fs_addr = fs_listener.local_addr().unwrap();
    let fs_release = Arc::new(AtomicBool::new(false));
    let fs_release_bg = fs_release.clone();
    let fs_stop = Arc::new(AtomicBool::new(false));
    let fs_stop_bg = fs_stop.clone();
    let fs_server = std::thread::spawn(move || {
        while !fs_stop_bg.load(Ordering::SeqCst) {
            let Ok((mut stream, _)) = fs_listener.accept() else {
                break;
            };
            if fs_stop_bg.load(Ordering::SeqCst) {
                break;
            }
            let release = fs_release_bg.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let target = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                if target.starts_with("/api/filesystem") {
                    while !release.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let (status, body) = if target == "/api/filesystem?includeFiles=" {
                        (
                            "200 OK",
                            serde_json::json!({
                                "entries": [
                                    {"name": "alpha", "path": "/srv/alpha", "type": "directory"},
                                    {"name": "beta", "path": "/srv/beta", "type": "directory"}
                                ],
                                "metadata": {
                                    "scope": "unrestricted",
                                    "currentPath": "/srv",
                                    "rootPath": "/srv",
                                    "homePath": "/home/me",
                                    "displayPath": "/srv",
                                    "pathKind": "absolute",
                                    "parentPath": "/"
                                }
                            }),
                        )
                    } else if target == "/api/filesystem?includeFiles=&path=%2Fsrv%2Falpha" {
                        (
                            "200 OK",
                            serde_json::json!({
                                "entries": [],
                                "metadata": {
                                    "scope": "unrestricted",
                                    "currentPath": "/srv/alpha",
                                    "rootPath": "/srv",
                                    "homePath": "/home/me",
                                    "displayPath": "/srv/alpha",
                                    "pathKind": "absolute",
                                    "parentPath": "/srv"
                                }
                            }),
                        )
                    } else {
                        ("404 Not Found", serde_json::json!({"error": "ENOENT"}))
                    };
                    let body = body.to_string();
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                } else {
                    std::thread::sleep(Duration::from_secs(5));
                }
            });
        }
    });

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.connection = Some(
                crate::backend::Backend::unauthenticated(&format!("http://{home_addr}/")).unwrap(),
            );
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::fixture_config(
            &mut s,
            &format!("http://{home_addr}/"),
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "remoteServers": [
                    {
                        "id": "srv-studio",
                        "name": "Studio",
                        "baseUrl": "https://studio.local:9899",
                        "skipTlsVerify": false
                    }
                ]
            }),
        );

        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.on_key =
            Some(|s, event, tx| crate::strings::with_locale("en", || shell::keys(s, event, tx)));
        rt.frame(0.0);
        rt.frame(0.02);

        // Local Home shows This computer + trailing folder action + saved server.
        assert!(rt.find("browse").is_some());
        assert!(rt.find("browse-folders").is_some());
        assert!(rt.find("launcher-saved-server-srv-studio").is_some());

        // Clicking a saved server keeps the 2-column Home screen and permanent Sources list (never flashes Connect).
        let (sx, sy) = rt.find("launcher-saved-server-srv-studio").unwrap();
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(0.02);
        rt.frame(0.02);

        assert!(
            rt.find("launcher-connect-card").is_none(),
            "auto-connecting a saved server must never flash the full-screen Connect card"
        );
        assert!(
            rt.find(theme::BROWSE_CARD_KEY).is_some() && rt.find(theme::RECENT_CARD_KEY).is_some(),
            "2-column Home Browse + Recent cards must stay visible while auto-connecting"
        );
        assert!(
            rt.find("browse").is_some()
                && rt.find("launcher-saved-server-srv-studio").is_some()
                && rt.find("browse-folders").is_some()
                && rt.find("saved-server-info").is_some()
                && rt.find("remote-server-loading").is_some(),
            "Sources and local browsing stay available while Recent tabs loads"
        );
        assert!(
            rt.find("saved-server-back").is_none()
                && rt.find("saved-server-request-device-access").is_none()
                && rt.find("connect").is_none()
                && rt.find("launcher-home-status").is_none(),
            "auto-connecting must keep permanent Sources list without Back to Browse or premature auth buttons"
        );
        assert!(
            rt.elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-recent-card-count")),
            "Recent tabs header count must stay hidden while auto-connecting"
        );

        // Info trigger in Recent tabs header reveals name — baseUrl on demand.
        let (ix, iy) = rt.find("saved-server-info").unwrap();
        rt.pointer_down(ix, iy);
        rt.pointer_up(ix, iy);
        rt.frame(0.02);
        assert!(
            rt.accessibility_json()
                .to_string()
                .contains("Studio — https://studio.local:9899"),
            "info trigger must expose server name and baseUrl on demand"
        );

        // Once connected, the selected server row exposes its trailing folder button and empty Recent tabs offers Browse folders.
        let remote_backend =
            crate::backend::Backend::unauthenticated(&format!("http://{fs_addr}/")).unwrap();
        rt.update(|s, tx| {
            let l = s.screen.launcher_mut().unwrap();
            l.pending = false;
            l.saved_server_connecting = false;
            launcher::apply_connected_for_test(s, remote_backend.clone(), "srv-remote".into(), tx);
        });
        rt.frame(0.02);
        assert!(
            rt.find("launcher-saved-server-srv-studio-browse").is_some()
                && rt.find("recent-empty-browse").is_some(),
            "connected saved server must show trailing folder button on server row and Browse button in empty Recent tabs"
        );

        // Clicking the trailing folder button opens DirectoryBrowserDialog targeting the saved server.
        fs_release.store(true, Ordering::SeqCst);
        let (fx, fy) = rt.find("launcher-saved-server-srv-studio-browse").unwrap();
        rt.pointer_down(fx, fy);
        rt.pointer_up(fx, fy);
        let until = Instant::now() + Duration::from_secs(5);
        while rt.find("directory-browser-row-0").is_none() {
            assert!(
                Instant::now() < until,
                "DirectoryBrowserDialog never listed remote server folders"
            );
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }

        rt.frame(1.0);
        let nodes = rt.elements();
        let rect = |key| {
            nodes
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let source = rect("launcher-saved-server-srv-studio-row");
        let popup = rect("directory-browser");
        assert!(
            popup[1] >= source[1] + source[3] - 1.0,
            "source={source:?} popup={popup:?}"
        );
        assert!((popup[0] - source[0]).abs() <= 2.0);
        rt.pointer_down(8.0, source[1]);
        rt.pointer_up(8.0, source[1]);
        rt.frame(0.02);
        assert!(!shell::directory_browser::is_open(&rt.state));
        rt.update(|s, tx| {
            shell::poll(s, tx);
        });
        rt.frame(1.0);
        let (fx, fy) = rt.find("launcher-saved-server-srv-studio-browse").unwrap();
        rt.pointer_down(fx, fy);
        rt.pointer_up(fx, fy);
        rt.frame(0.02);
        assert!(
            shell::directory_browser::is_open(&rt.state),
            "folder trigger did not reopen the popup"
        );
        let until = Instant::now() + Duration::from_secs(5);
        while rt.find("directory-browser-row-0").is_none() {
            assert!(Instant::now() < until, "popup did not reopen");
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }
        // Navigate into /srv/alpha and open it on the saved server.
        let (ax, ay) = rt.find("directory-browser-row-0").unwrap();
        rt.pointer_down(ax, ay);
        rt.pointer_up(ax, ay);
        let until = Instant::now() + Duration::from_secs(5);
        while rt.find("directory-browser-row-0").is_some()
            || !rt.accessibility_json().to_string().contains("/srv/alpha")
        {
            assert!(Instant::now() < until, "did not navigate into /srv/alpha");
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }
        let (ox, oy) = rt.find("directory-browser-open").unwrap();
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.02);
        assert!(
            !shell::directory_browser::is_open(&rt.state),
            "confirming Open in DirectoryBrowserDialog must close the dialog"
        );
        assert_eq!(
            rt.state.screen.launcher().unwrap().folder.text,
            "/srv/alpha",
            "DirectoryBrowserDialog Open must start opening the chosen remote folder"
        );

        // Clear pending open and verify 1-click switch back to This computer via the permanent Sources row.
        rt.update(|s, _| {
            let l = s.screen.launcher_mut().unwrap();
            l.clear_pending_for_test();
        });
        rt.frame(0.02);
        let (bx, by) = rt.find("browse").unwrap();
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.02);
        assert!(
            rt.state.screen.launcher().unwrap().saved_server.is_none(),
            "clicking This computer must 1-click switch back from a saved server to local"
        );
        assert!(rt.find("launcher-saved-server-srv-studio").is_some());
    });

    home_stop.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(home_addr);
    let _ = home_server.join();
    fs_stop.store(true, Ordering::SeqCst);
    fs_release.store(true, Ordering::SeqCst);
    let _ = std::net::TcpStream::connect(fs_addr);
    let _ = fs_server.join();
}

#[test]
fn saved_server_auth_failure_renders_inline_credentials_and_pairing_inside_right_panel() {
    crate::strings::with_locale("en", || {
        for (url, expect_pairing, expect_password, expect_request_access) in [
            ("https://studio.local:9899", true, true, true),
            ("http://127.0.0.1:9899", false, true, false),
            ("https://studio.opentunnel.xyz", true, false, true),
            ("HTTPS://STUDIO.OPENTUNNEL.XYZ.", true, false, true),
        ] {
            let mut s = connected_home_state();
            {
                let l = s.screen.launcher_mut().unwrap();
                l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
            }
            settings::fixture_config(
                &mut s,
                "http://127.0.0.1:1/",
                serde_json::json!({ "locale": "en", "multiBackend": true }),
            );
            settings::fixture_state(
                &mut s,
                serde_json::json!({
                    "locale": "en",
                    "remoteServers": [{
                        "id": "srv-test",
                        "name": "Studio",
                        "baseUrl": url,
                        "skipTlsVerify": false
                    }]
                }),
            );
            let profile = codenomad_client::settings::servers::RemoteServerProfile {
                id: "srv-test".into(),
                name: "Studio".into(),
                base_url: url.into(),
                skip_tls_verify: false,
                tls_pin: None,
                ssh: None,
                extra: Default::default(),
            };
            let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
            rt.frame(0.0);
            rt.update(|s, tx| {
                assert!(launcher::saved_server::select(s, profile.clone(), true, tx));
                let l = s.screen.launcher_mut().unwrap();
                l.pending = false;
                l.saved_server_connecting = false;
                l.connection = None;
                l.password_required = true;
                l.error = Some("remoteBrowse.connectionRequired");
            });
            rt.frame(0.02);
            rt.frame(0.02);

            assert!(
                rt.find("launcher-connect-card").is_none(),
                "{url}: auth failure must stay inline in 2-column Home"
            );
            assert!(
                rt.find(theme::BROWSE_CARD_KEY).is_some()
                    && rt.find("browse").is_some()
                    && rt.find("launcher-saved-server-srv-test").is_some()
                    && rt.find("connect").is_some(),
                "{url}: permanent Sources list must stay interactive while inline auth controls render in Recent tabs"
            );
            assert_eq!(
                rt.find("saved-server-pairing").is_some(),
                expect_pairing,
                "{url}: pairing field visibility"
            );
            assert_eq!(
                rt.find("saved-server-username").is_some() && rt.find("server-password").is_some(),
                expect_password,
                "{url}: username/password visibility"
            );
            assert_eq!(
                rt.find("saved-server-request-device-access").is_some(),
                expect_request_access,
                "{url}: Request access visibility"
            );
            assert!(
                rt.elements()
                    .iter()
                    .all(|el| el.key.as_deref() != Some("launcher-recent-card-count")),
                "{url}: Recent tabs count must stay hidden while auth controls are shown"
            );
            assert!(
                rt.accessibility_json()
                    .to_string()
                    .contains(t("remoteBrowse.connectionRequired")),
                "{url}: inline auth error must be visible"
            );

            // Clicking This computer returns cleanly to local in 1 click.
            let (bx, by) = rt.find("browse").unwrap();
            rt.pointer_down(bx, by);
            rt.pointer_up(bx, by);
            rt.frame(0.02);
            assert!(
                rt.state.screen.launcher().unwrap().saved_server.is_none(),
                "{url}: clicking This computer must clear saved_server selection"
            );
        }
    });
}

#[test]
fn saved_server_ctrl_o_and_windows_drives_work_in_directory_browser_and_tab_switch_preserves_sources()
 {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut socket in listener.incoming().flatten() {
            let mut req = [0u8; 4096];
            let n = socket.read(&mut req).unwrap_or(0);
            let head = String::from_utf8_lossy(&req[..n]);
            let target = head.split_whitespace().nth(1).unwrap_or_default();
            let (status, body) = if target == "/api/filesystem?includeFiles=" {
                (
                    "200 OK",
                    serde_json::json!({
                        "entries": [{"name": "C:\\", "path": "C:\\", "type": "directory"}],
                        "metadata": {
                            "scope": "unrestricted",
                            "currentPath": "__drives__",
                            "rootPath": "__drives__",
                            "displayPath": "Drives",
                            "pathKind": "drives"
                        }
                    }),
                )
            } else {
                (
                    "200 OK",
                    serde_json::json!({
                        "entries": [{"name": "repo", "path": "C:\\repo", "type": "directory"}],
                        "metadata": {
                            "scope": "unrestricted",
                            "currentPath": "C:\\",
                            "rootPath": "C:\\",
                            "displayPath": "C:\\",
                            "pathKind": "absolute",
                            "parentPath": "__drives__"
                        }
                    }),
                )
            };
            let body = body.to_string();
            let _ = socket.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });

    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::fixture_config(
            &mut s,
            "http://127.0.0.1:1/",
            serde_json::json!({
                "locale": "en",
                "multiBackend": true,
                "hotkeys": { "browse-folder": [{ "key": "o", "mod": true }] }
            }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "remoteServers": [{
                    "id": "srv-win",
                    "name": "WinBox",
                    "baseUrl": "https://winbox.local:9899",
                    "skipTlsVerify": false
                }]
            }),
        );
        let backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "srv-win".into(),
            name: "WinBox".into(),
            base_url: "https://winbox.local:9899".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.on_key =
            Some(|s, event, tx| crate::strings::with_locale("en", || shell::keys(s, event, tx)));
        rt.frame(0.0);
        let remote_tab = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        rt.update(|s, tx| {
            let l = s.screen.launcher_mut().unwrap();
            launcher::saved_server::activate(
                l,
                Some(launcher::saved_server::Selection::fixture_connected(
                    profile.clone(),
                    backend.clone(),
                    "srv-remote".into(),
                )),
            );
            launcher::apply_connected_for_test(s, backend.clone(), "srv-remote".into(), tx);
        });
        rt.frame(0.02);

        // Ctrl+O on a connected saved server opens DirectoryBrowserDialog.
        settings::fixture_shortcuts(
            &rt.state,
            serde_json::json!({"browse-folder": [{"key": "o", "mod": true}]}),
        );
        let mods = rune::Mods {
            ctrl: !cfg!(target_os = "macos"),
            cmd: true,
            logo: cfg!(target_os = "macos"),
            shift: false,
            alt: false,
        };
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('o'),
            mods,
        });
        let until = Instant::now() + Duration::from_secs(5);
        while rt.find("directory-browser-row-0").is_none() {
            assert!(
                Instant::now() < until,
                "Ctrl+O did not open DirectoryBrowserDialog and list __drives__"
            );
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }

        // At Windows __drives__, Open and New Folder must stay disabled until a drive is entered.
        let open_btn = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("directory-browser-open"))
            .expect("open button");
        let new_folder_btn = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("directory-browser-new-folder"))
            .expect("new folder button");
        assert!(
            !open_btn.focusable && !new_folder_btn.focusable,
            "Open and New Folder must stay disabled on Windows __drives__"
        );

        // Enter C:\ -> Open becomes enabled once C:\ finishes loading.
        let (dx, dy) = rt.find("directory-browser-row-0").unwrap();
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        let until = Instant::now() + Duration::from_secs(5);
        while rt.find("directory-browser-row-up").is_none()
            || !rt.accessibility_json().to_string().contains("repo")
        {
            assert!(Instant::now() < until, "did not navigate into C:\\");
            rt.update(|s, tx| {
                let _ = shell::poll(s, tx);
            });
            rt.frame(0.02);
            std::thread::sleep(Duration::from_millis(5));
        }
        let open_btn = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("directory-browser-open"))
            .expect("open button");
        assert!(open_btn.focusable, "Open must enable inside C:\\");

        // Close dialog, switch to tab-0, then back to the connected saved-server tab.
        let (cx, cy) = rt.find("directory-browser-cancel").unwrap();
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.02);
        rt.update(|s, tx| {
            workspace::select(s, "tab-0", tx);
        });
        rt.frame(0.02);
        rt.update(|s, tx| {
            workspace::select(s, &remote_tab, tx);
        });
        rt.frame(0.02);
        assert!(
            rt.find("browse").is_some()
                && rt.find("launcher-saved-server-srv-win").is_some()
                && rt.find("launcher-saved-server-srv-win-browse").is_some()
                && rt.find("recent-empty-browse").is_some(),
            "returning to a connected saved-server tab must keep permanent Sources list and folder actions ready"
        );
    });
}

#[test]
fn recent_tabs_header_exposes_the_server_name_on_its_icon() {
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": [{"path": "/only-on-host"}],
                "remoteServers": [
                    {
                        "id": "srv-studio",
                        "name": "Studio",
                        "baseUrl": "https://studio.local:9899",
                        "skipTlsVerify": false
                    }
                ]
            }),
        );
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        // Local This computer keeps icon-only Recent tabs header.
        assert!(
            rt.elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("recent-source-name")),
            "local Home must keep icon-only Recent tabs source indicator"
        );

        // Switching to a saved server changes the recent list and the accessible icon.
        assert!(rt.find(&recent::recent_row_key("/only-on-host")).is_some());
        let profile = settings::remote_servers_snapshot(&rt.state).remove(0);
        rt.update(|s, _| {
            let l = s.screen.launcher_mut().unwrap();
            let server = launcher::saved_server::Selection::fixture_connected(
                profile,
                holding_backend(),
                "srv-remote".into(),
            );
            *server.recent_folders.lock().unwrap() = launcher::remote_recents::snapshot(
                serde_json::json!({"recentFolders":[{"path": "/opened-on-phone", "projectName": "Studio project"}]}),
            );
            launcher::saved_server::activate(l, Some(server));
        });
        rt.frame(0.02);
        assert!(
            rt.find(&recent::recent_row_key("/opened-on-phone"))
                .is_some()
        );
        let entries = recent::collect_recent_entries(&rt.state);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "/opened-on-phone");
        assert_eq!(entries[0].display_name, "Studio project");
        assert!(entries[0].open_tab_key.is_none());
        let elements = rt.elements();
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("recent-source-name"))
        );
        assert!(
            elements
                .iter()
                .any(|el| el.key.as_deref() == Some("saved-server-info")
                    && el.label.as_deref() == Some("Studio"))
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn saved_server_device_approval_shows_explicit_cancel_button_and_hides_recent_count() {
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        settings::fixture_config(
            &mut s,
            "http://127.0.0.1:1/",
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        let backend = holding_backend();
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "srv-approval".into(),
            name: "Studio".into(),
            base_url: "https://studio.opentunnel.xyz".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let _updates = {
            let l = s.screen.launcher_mut().unwrap();
            l.saved_server = Some(launcher::saved_server::Selection::fixture_connected(
                profile,
                backend.clone(),
                "srv-remote".into(),
            ));
            l.connection = Some(backend);
            l.saved_server_connecting = true;
            l.pending = true;
            let (out, rx) = crate::bounded(1);
            l.result = Some(rx);
            let updates = l.access_request.begin();
            (out, updates)
        };
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.frame(0.02);

        assert!(
            rt.find("saved-server-cancel-approval").is_some(),
            "device approval wait must render an explicit visible Cancel text button"
        );
        assert!(
            rt.elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("launcher-recent-card-count")),
            "Recent tabs header count must stay hidden during device approval"
        );

        let (cx, cy) = rt.find("saved-server-cancel-approval").unwrap();
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.02);
        assert!(
            !rt.state.screen.launcher().unwrap().saved_server_connecting,
            "clicking Cancel during device approval must cancel the pending request"
        );
    });
}

#[test]
fn switching_from_pin_mismatch_saved_server_clears_error_and_connects_next_server() {
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::fixture_config(
            &mut s,
            "http://127.0.0.1:1/",
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "remoteServers": [
                    {
                        "id": "srv-a",
                        "name": "Server A",
                        "baseUrl": "https://a.local:9899",
                        "skipTlsVerify": false
                    },
                    {
                        "id": "srv-b",
                        "name": "Server B",
                        "baseUrl": "https://b.local:9899",
                        "skipTlsVerify": false
                    }
                ]
            }),
        );
        let profiles = settings::remote_servers_snapshot(&s);
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);

        // Select Server A and put it in a PinMismatch failure state.
        rt.update(|s, tx| {
            assert!(launcher::saved_server::select(
                s,
                profiles[0].clone(),
                true,
                tx
            ));
            let l = s.screen.launcher_mut().unwrap();
            l.clear_pending_for_test();
            l.saved_server_connecting = false;
            l.connection = None;
            l.error =
                Some(codenomad_client::settings::servers::ServerError::PinMismatch.error_key());
        });
        rt.frame(0.02);
        assert_eq!(
            rt.state.screen.launcher().unwrap().error,
            Some(codenomad_client::settings::servers::ServerError::PinMismatch.error_key())
        );

        // 1-click switch directly to Server B must clear PinMismatch and start connecting Server B.
        let (bx, by) = rt.find("launcher-saved-server-srv-b").unwrap();
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.02);
        let l = rt.state.screen.launcher().unwrap();
        assert_eq!(
            l.saved_server.as_ref().map(|sel| sel.profile.id.as_str()),
            Some("srv-b")
        );
        assert_eq!(
            l.error, None,
            "switching saved servers must clear prior PinMismatch error"
        );
        assert!(
            l.pending && l.saved_server_connecting,
            "switching away from a PinMismatch server must start connecting the newly selected server"
        );
    });
}

#[test]
fn recent_tabs_separate_opening_device_and_destination() {
    use launcher::device_tabs::key;
    let mut s = connected_home_state();
    let phone = "01234567-1234-4321-8000-0123456789ab";
    let folder = "/srv/shared";
    let remote = key("studio", "other", folder, false);
    let local = key("", "srv-1", folder, false);
    settings::fixture_state(
        &mut s,
        serde_json::json!({
            "recentFolders": [{"path": folder, "lastAccessed": 1}],
            "remoteServers": [{"id":"studio", "name":"Studio", "baseUrl":"https://studio.example:9898", "skipTlsVerify":false}],
            "deviceTabs": {
                "computer":{"rows":{(remote.clone()):{"key":remote,"profile":"studio","server":"other","path":folder,"time":2,"sidecar":false}}},
                (phone):{"os":"web","deviceName":"Linux · Chrome","open":[{"key":local,"server":"srv-1","profile":"","path":folder,"sidecar":false,"name":"Mobile"}]}
            }
        }),
    );
    let pc = recent::collect_recent_entries(&s);
    assert_eq!(pc.len(), 2);
    assert_ne!(pc[0].row_key(), pc[1].row_key());
    assert!(
        !pc[0].can_seed_clone(),
        "a saved-server path cannot seed a local clone"
    );
    assert!(pc[1].can_seed_clone());
    assert!(matches!(&pc[0].kind, recent::RecentKind::Device(target) if target.profile=="studio"));
    let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
    rt.frame(0.0);
    // A home phone stays reachable when browsing another server. Its paths must
    // still resolve against the primary host, even if the other server has no phones.
    let profile = settings::remote_servers_snapshot(&rt.state).remove(0);
    rt.update(|s, _| {
        let server = launcher::saved_server::Selection::fixture_connected(
            profile,
            holding_backend(),
            "other".into(),
        );
        launcher::saved_server::activate(s.screen.launcher_mut().unwrap(), Some(server));
    });
    rt.frame(0.02);
    let (x, y) = rt.find(&format!("launcher-device-{phone}")).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    let rows = recent::collect_recent_entries(&rt.state);
    assert!(rt.state.screen.launcher().unwrap().saved_server.is_none());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].display_name, "Mobile");
    assert!(rows[0].open_elsewhere);
    assert!(rows[0].open_tab_key.is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn remote_open_records_only_on_the_opening_computer() {
    crate::platform::block_on(async {
        let host = crate::files::test_http::Http::new().await;
        let remote = crate::files::test_http::Http::new().await;
        let mut s = connected_home_state();
        settings::fixture_state(
            &mut s,
            serde_json::json!({"remoteServers":[{
                "id":"studio","name":"Studio","baseUrl":"https://studio.example:9898","skipTlsVerify":false
            }]}),
        );
        let profile = settings::remote_servers_snapshot(&s).remove(0);
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(host.backend.clone());
        launcher::saved_server::activate(
            l,
            Some(launcher::saved_server::Selection::fixture_connected(
                profile,
                remote.backend.clone(),
                "other".into(),
            )),
        );
        launcher::menus::remember_recent(&mut s, "/srv/app", 123);
        assert!(recent::collect_recent_entries(&s).is_empty());
        let app_key = launcher::device_tabs::key("studio", "other", "/srv/app", false);
        launcher::device_tabs::rename(&mut s, &app_key, "My studio");
        launcher::menus::remember_recent(&mut s, "/srv/app", 124);
        assert_eq!(
            launcher::device_tabs::folder_name(&s, "/srv/app").as_deref(),
            Some("My studio")
        );
        let phone = "01234567-1234-4321-8000-0123456789ab";
        let folder = "/srv/mobile";
        let key = launcher::device_tabs::key("", "other", folder, false);
        let nested = launcher::device_tabs::key("nested", "third", folder, false);
        let l = s.screen.launcher_mut().unwrap();
        *l.saved_server
            .as_ref()
            .unwrap()
            .recent_folders
            .lock()
            .unwrap() =
            launcher::remote_recents::snapshot(serde_json::json!({"deviceTabs":{(phone):{
                "os":"ios", "open":[
                    {"key":key,"profile":"","server":"other","path":folder,"sidecar":false},
                    {"key":nested,"profile":"nested","server":"third","path":folder,"sidecar":false}
                ]
            }}}));
        l.device_tabs.selected = Some(phone.to_owned());
        let mobile = recent::collect_recent_entries(&s);
        assert_eq!(mobile.len(), 1);
        assert!(mobile[0].open_elsewhere);
        assert!(matches!(&mobile[0].kind, recent::RecentKind::Device(target)
            if target.profile == "studio" && target.server == "other" && target.path == folder));
        let mut rt = Runtime::new(s, crate::view, (1000.0, 720.0), Env::default());
        rt.update(|s, tx| {
            launcher::device_tabs::poll(s, tx);
        });
        let request = host.accept().await;
        assert!(request.header.starts_with("PATCH /api/storage/state/ui "));
        let rows = request.body["deviceTabs"]["computer"]["rows"]
            .as_object()
            .unwrap();
        let row = rows.values().next().unwrap();
        assert_eq!(row["profile"], "studio");
        assert_eq!(row["server"], "other");
        assert_eq!(row["path"], "/srv/app");
        assert_eq!(row["name"], "My studio");
        assert!(request.body.get("recentFolders").is_none());
        let result = request.body.clone();
        request.reply(200, result).await;
        assert!(rt.state.screen.launcher().unwrap().recent_writes.is_empty());
    });
}

#[test]
fn local_source_row_stays_this_computer_and_opening_remote_folder_keeps_recent_tabs_visible() {
    crate::strings::with_locale("en", || {
        let mut s = connected_home_state();
        {
            let l = s.screen.launcher_mut().unwrap();
            l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
        }
        settings::fixture_config(
            &mut s,
            "http://127.0.0.1:1/",
            serde_json::json!({ "locale": "en", "multiBackend": true }),
        );
        settings::fixture_state(
            &mut s,
            serde_json::json!({
                "locale": "en",
                "remoteServers": [{
                    "id": "srv-studio",
                    "name": "Studio",
                    "baseUrl": "https://studio.example:9899",
                    "skipTlsVerify": false
                }]
            }),
        );
        let profile = settings::remote_servers_snapshot(&s).remove(0);
        let remote_backend = holding_backend();
        let mut rt = Runtime::new(s, crate::view, (1120.0, 760.0), Env::new(false, 1.0));
        rt.frame(0.0);

        rt.update(|s, tx| {
            let l = s.screen.launcher_mut().unwrap();
            launcher::saved_server::activate(
                l,
                Some(launcher::saved_server::Selection::fixture_connected(
                    profile.clone(),
                    remote_backend.clone(),
                    "srv-remote".into(),
                )),
            );
            launcher::apply_connected_for_test(s, remote_backend.clone(), "srv-remote".into(), tx);
            s.screen.launcher_mut().unwrap().version_meta = Some(launcher::VersionMeta {
                local_request: Some(false),
                ..Default::default()
            });
        });
        rt.frame(0.02);

        let browse_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("browse"))
            .expect("This computer row");
        assert_eq!(
            browse_el.label.as_deref(),
            Some(t("folderSelection.browseMenu.thisComputer")),
            "This computer row must reflect the primary home host, not the remote server's localRequest=false"
        );

        // Starting to open a folder on the already-connected saved server must keep Recent tabs
        // visible instead of flipping the right panel back to the Connecting spinner.
        let phone = "01234567-1234-4321-8000-0123456789ab";
        rt.update(|s, tx| {
            let l = s.screen.launcher_mut().unwrap();
            *l.saved_server
                .as_ref()
                .unwrap()
                .recent_folders
                .lock()
                .unwrap() = launcher::remote_recents::snapshot(serde_json::json!({
                "deviceTabs": {(phone): {"os": "android", "open": []}}
            }));
            launcher::choose_project(s, "/srv/app", tx);
        });
        rt.frame(0.02);
        assert!(
            rt.find("remote-server-loading").is_none(),
            "opening a folder on an already-connected saved server must not replace Recent tabs with Connecting"
        );
        assert!(
            rt.find("recent-empty-browse").is_some(),
            "Recent tabs body must stay visible while opening a folder on a connected saved server"
        );
        assert!(rt.state.screen.launcher().unwrap().pending);
        let (x, y) = rt.find(&format!("launcher-device-{phone}")).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let l = rt.state.screen.launcher().unwrap();
        assert_eq!(l.device_tabs.selected.as_deref(), Some(phone));
        assert_eq!(l.server_id.as_deref(), Some("srv-remote"));
        assert!(
            !l.pending && l.result.is_none(),
            "late folder replies must be detached"
        );
    });
}
