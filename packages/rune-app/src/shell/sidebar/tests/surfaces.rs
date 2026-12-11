use super::{
    click, english, english_shell, find_node, hebrew, ready_agent, ready_project_state, settle,
};
use crate::{
    Phase,
    agent_api::{Form, FormOwner, Permission},
    strings, workspace,
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, edit::TextEdit};
use rune_theme_codenomad::{field_kit, kit};
#[test]
fn sidebar_surfaces_search_semantics_and_header_order_match_solid_in_light_and_dark() {
    for dark in [false, true] {
        let mut state = ready_project_state();
        state.screen.launcher_mut().unwrap().show_search = true;
        let mut rt = Runtime::new(state, english, (1400.0, 900.0), Env::new(dark, 1.0));
        settle(&mut rt);

        let elements = rt.elements();
        let panel = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sessions-panel"))
            .expect("docked sessions-panel");
        let body = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sessions-sidebar-body"))
            .expect("docked sessions-sidebar-body");
        let search_bar = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-search-bar"))
            .expect("session-search-bar");
        let search_field = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-search"))
            .expect("session-search");

        assert_eq!(panel.fill, kit(dark).c.layer_01);
        assert_eq!(
            body.fill.a, 0.0,
            "docked sidebar body should inherit surface-secondary from sessions-panel"
        );
        assert_eq!(search_field.fill, field_kit(dark).c.bg_base);
        assert!(
            search_field.rect[0] > search_bar.rect[0],
            "search bar must pad the search field away from panel edges"
        );
        assert!(
            search_field.rect[2] > 0.0 && search_field.rect[3] > 0.0,
            "search field must have non-zero bounds"
        );

        let new_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-new"))
            .expect("session-new");
        let search_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-search-toggle"))
            .expect("session-search-toggle");
        let back_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sessionList.history.back"))
            .expect("back button");
        let forward_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("sessionList.history.forward"))
            .expect("forward button");
        assert!(
            back_btn.rect[0] < forward_btn.rect[0]
                && forward_btn.rect[0] < new_btn.rect[0]
                && new_btn.rect[0] < search_btn.rect[0],
            "header must place Back/Forward before centered title and New/Search trailing in LTR: back={} forward={} new={} search={}",
            back_btn.rect[0],
            forward_btn.rect[0],
            new_btn.rect[0],
            search_btn.rect[0]
        );

        let mut floating_state = ready_project_state();
        floating_state.screen.launcher_mut().unwrap().show_search = true;
        let mut floating_rt =
            Runtime::new(floating_state, english, (390.0, 844.0), Env::new(dark, 1.0));
        settle(&mut floating_rt);
        click(&mut floating_rt, "sessions-panel-toggle");
        assert!(floating_rt.state.shell.has_floating() && floating_rt.state.shell.visible(0));

        let floating_els = floating_rt.elements();
        let floating_body = floating_els
            .iter()
            .find(|el| el.key.as_deref() == Some("sessions-sidebar-body"))
            .expect("floating sessions-sidebar-body");
        let floating_search = floating_els
            .iter()
            .find(|el| el.key.as_deref() == Some("session-search"))
            .expect("floating session-search");
        assert_eq!(floating_body.fill, kit(dark).c.layer_02);
        assert_eq!(floating_search.fill, field_kit(dark).c.bg_base);
    }
}

#[test]
fn sidebar_rtl_mirrors_header_actions_and_preserves_keyboard_and_untitled_fallback() {
    let state = ready_project_state();
    let mut rt = Runtime::new(state, hebrew, (1400.0, 900.0), Env::new(false, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let search_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-search-toggle"))
        .expect("rtl session-search-toggle");
    let new_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-new"))
        .expect("rtl session-new");
    let forward_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("sessionList.history.forward"))
        .expect("rtl forward");
    let back_btn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("sessionList.history.back"))
        .expect("rtl back");
    assert!(
        search_btn.rect[0] < new_btn.rect[0]
            && new_btn.rect[0] < forward_btn.rect[0]
            && forward_btn.rect[0] < back_btn.rect[0],
        "RTL header must mirror Back/Forward leading and New/Search trailing: search={} new={} forward={} back={}",
        search_btn.rect[0],
        new_btn.rect[0],
        forward_btn.rect[0],
        back_btn.rect[0]
    );

    let tree = rt.accessibility_json();
    let second = find_node(&tree, "session-second").expect("untitled session node");
    assert_eq!(
        second["name"],
        strings::with_locale("he", || crate::strings::t("sessionList.session.untitled")),
        "untitled session must expose Hebrew fallback name: {second}"
    );
}

#[test]
fn sidebar_empty_no_match_loading_and_error_states_have_clean_roles() {
    let mut empty = ready_project_state();
    empty.screen.launcher_mut().unwrap().sessions.clear();
    let mut rt = Runtime::new(empty, english, (1400.0, 900.0), Env::new(false, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let empty_node = find_node(&tree, "sessions-empty").expect("empty sessions note");
    assert_eq!(empty_node["role"], "status");
    assert!(find_node(&tree, "sessions-search-empty").is_none());

    let mut no_match = ready_project_state();
    {
        let l = no_match.screen.launcher_mut().unwrap();
        l.show_search = true;
        l.search = TextEdit::new("zzzz-no-such-session");
    }
    let mut rt = Runtime::new(no_match, english, (1400.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let no_match_node = find_node(&tree, "sessions-search-empty").expect("no-match search note");
    assert_eq!(no_match_node["role"], "status");
    assert_eq!(no_match_node["name"], "No results found");
    assert!(find_node(&tree, "sessions-empty").is_none());

    let mut loading = ready_project_state();
    {
        let l = loading.screen.launcher_mut().unwrap();
        l.sessions.clear();
        l.pending = true;
    }
    let mut rt = Runtime::new(
        loading,
        english_shell,
        (1400.0, 900.0),
        Env::new(false, 1.0),
    );
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let loading_node = find_node(&tree, "sessions-loading").expect("initial loading note");
    assert_eq!(loading_node["role"], "status");
    assert_eq!(loading_node["name"], "Loading sessions…");
    assert!(find_node(&tree, "sessions-empty").is_none());

    let mut errored = ready_project_state();
    {
        let l = errored.screen.launcher_mut().unwrap();
        l.sessions.clear();
        l.error = Some("sessionList.reload.error");
    }
    let mut rt = Runtime::new(errored, english, (1400.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let err_node = find_node(&tree, "sessions-error").expect("sessions error alert");
    assert_eq!(err_node["role"], "alert");
    assert!(find_node(&tree, "sessions-empty").is_none());
    let retry = find_node(&tree, "refresh-sessions").expect("retry button");
    assert_eq!(retry["name"], "Retry");
}

#[test]
fn sidebar_active_session_exposes_live_status_badge_and_keeps_keyboard_navigation() {
    let mut working = ready_project_state();
    working.phase = Phase::Streaming;
    let mut rt = Runtime::new(working, english, (1400.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let badge = find_node(&tree, "session-status-session").expect("working status badge");
    assert_eq!(badge["role"], "status");
    assert_eq!(badge["name"], "Working");

    let mut retrying = ready_project_state();
    retrying.phase = Phase::Reconnecting;
    let project_id = retrying
        .screen
        .launcher()
        .unwrap()
        .project
        .as_ref()
        .unwrap()
        .id
        .clone();
    let mut running_agent = ready_agent(&retrying, &project_id, "session");
    running_agent.online = true;
    running_agent.running = true;
    running_agent.current = Some(serde_json::json!({"providerID":"fixture","id":"fixture-model"}));
    retrying.agent = Some(running_agent);
    let (commands, _input) = codenomad_client::bounded(1);
    retrying.commands = Some(commands);
    retrying.draft = rune::edit::TextEdit::new("Follow-up");
    let mut rt = Runtime::new(retrying, english, (1400.0, 900.0), Env::new(true, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let badge = find_node(&tree, "session-status-session").expect("reconnecting status badge");
    assert_eq!(badge["role"], "status");
    assert_eq!(badge["name"], "Reconnecting");
    let badge = find_node(&tree, "session-header-status").expect("reconnecting header badge");
    assert_eq!(badge["name"], "Reconnecting");

    rt.update(|s, _| {
        s.phase = Phase::Streaming;
        workspace::fixture_session_marker(
            s,
            "session",
            None,
            workspace::SessionRowStatus::Retrying {
                seconds: 12,
                attempt: 2,
                message: "Rate limited".into(),
            },
        );
    });
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let badge = find_node(&tree, "session-header-status").expect("provider retry header badge");
    assert!(
        badge["name"]
            .as_str()
            .unwrap_or("")
            .starts_with("Retrying in ")
    );
    assert!(crate::composer::can_send(&rt.state));
    let model = find_node(&tree, "composer-model-selector").expect("selected model during retry");
    assert!(
        model["name"]
            .as_str()
            .unwrap_or("")
            .contains("fixture-model")
    );
    assert!(
        !model["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|state| state == "disabled"))
    );

    let mut perm = ready_project_state();
    perm.phase = Phase::Streaming;
    let project_id = perm
        .screen
        .launcher()
        .unwrap()
        .project
        .as_ref()
        .unwrap()
        .id
        .clone();
    let mut agent = ready_agent(&perm, &project_id, "session");
    agent.permissions.push(Permission {
        tool: None,
        diff: None,
        id: "perm-1".into(),
        session_id: String::new(),
        action: "bash".into(),
        resources: vec![],
        message: String::new(),
        supported: true,
        can_save: true,
    });
    perm.agent = Some(agent);
    let mut rt = Runtime::new(perm, english, (1400.0, 900.0), Env::new(false, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let badge = find_node(&tree, "session-status-session").expect("permission status badge");
    assert_eq!(badge["role"], "status");
    assert_eq!(badge["name"], "Needs Permission");

    let mut question = ready_project_state();
    let project_id = question
        .screen
        .launcher()
        .unwrap()
        .project
        .as_ref()
        .unwrap()
        .id
        .clone();
    let mut agent = ready_agent(&question, &project_id, "session");
    agent.forms.push(Form {
        id: "form-1".into(),
        owner: FormOwner::Session,
        title: "Choose".into(),
        fields: vec![],
        tool: None,
        infer_websearch: false,
    });
    question.agent = Some(agent);
    let mut rt = Runtime::new(question, english, (1400.0, 900.0), Env::new(false, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let badge = find_node(&tree, "session-status-session").expect("input status badge");
    assert_eq!(badge["role"], "status");
    assert_eq!(badge["name"], "Needs Input");

    rt.update(|_, tx| tx.focus("session-session", true));
    settle(&mut rt);
    let down = KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    };
    rt.key(down.clone());
    settle(&mut rt);
    rt.key_up(down);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("session-second")),
        "Down arrow in session list focus group must reach the next session row"
    );
}

#[test]
fn sidebar_hides_permanent_form_and_refresh_and_exposes_desktop_and_phone_actions() {
    // When no session is selected, neither the permanent create form nor the
    // permanent Refresh button is rendered, and the header renders uppercase SESSIONS.
    let mut launcher_state = ready_project_state();
    launcher_state.show_launcher();
    let mut rt = Runtime::new(
        launcher_state,
        english,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    settle(&mut rt);

    assert!(
        rt.find("session-create-form").is_none() && rt.find("session-title").is_none(),
        "permanent create form must stay hidden when no session is selected"
    );
    assert!(
        rt.find("refresh-sessions").is_none(),
        "permanent Refresh button must not render outside error states"
    );
    // Desktop inline Copy ID action reveals on row hover and copies the session id to the clipboard.
    let (row_x, row_y) = rt.find("session-session").expect("active session row");
    rt.pointer_move(row_x, row_y);
    settle(&mut rt);
    click(&mut rt, "session-copy-session");
    assert_eq!(
        clipboard.text().map(|s| s.to_string()).as_deref(),
        Some("session")
    );

    // at phone width 411x914, the full-screen floating drawer renders a visible `...`
    // overflow button on every row and opens the session action menu on tap.
    let phone_state = ready_project_state();
    let mut phone_rt = Runtime::new(phone_state, english, (411.0, 914.0), Env::new(true, 1.0));
    let phone_clip = rune::clipboard::memory();
    phone_rt.use_clipboard(&phone_clip);
    settle(&mut phone_rt);
    click(&mut phone_rt, "sessions-panel-toggle");

    assert!(phone_rt.find("session-create-form").is_none());
    assert!(phone_rt.find("refresh-sessions").is_none());
    assert!(
        phone_rt.find("session-actions-session:trigger").is_some()
            && phone_rt.find("session-actions-second:trigger").is_some(),
        "every row in the phone drawer must expose a visible overflow actions trigger"
    );
    click(&mut phone_rt, "session-actions-second:trigger");
    assert!(
        phone_rt.find("session-actions-second:menu").is_some(),
        "tapping the row overflow trigger must open the session actions menu"
    );
    click(&mut phone_rt, "session-actions-second:item:copy-id");
    assert_eq!(
        phone_clip.text().map(|s| s.to_string()).as_deref(),
        Some("second")
    );
    assert!(
        phone_rt.find("session-actions-second:menu").is_none(),
        "activating a menu item must close the session action menu"
    );

    // Bloquant #2: keyboard access to desktop inline actions (Right/Left + Down from action)
    // and to phone/floating overflow menu trigger (Right -> Enter -> Escape).
    rt.update(|_, tx| tx.focus("session-session", true));
    settle(&mut rt);
    for key in [Key::Right, Key::Right, Key::Left, Key::Down] {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(ev.clone());
        settle(&mut rt);
        rt.key_up(ev);
    }
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("session-second")),
        "Right/Left must reach desktop row actions and Down from an action must advance to the next row"
    );

    // Step explicitly across all 6 Solid inline actions in order once favorites are ready.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.connection =
                Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
        }
        crate::shell::session_actions::fixture_favorites(s, &[]);
    });
    settle(&mut rt);
    rt.update(|_, tx| tx.focus("session-session", true));
    settle(&mut rt);
    let right = KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    };
    for expected in [
        "session-rename-session",
        "session-copy-session",
        "session-reload-session",
        "session-archive-session",
        "session-delete-session",
        "session-favorite-session",
    ] {
        rt.key(right.clone());
        settle(&mut rt);
        rt.key_up(right.clone());
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.focused && el.key.as_deref() == Some(expected)),
            "Right arrow must reach {expected} in Solid action order"
        );
    }

    // Phone/floating drawer: Right reaches the overflow trigger, Enter opens the menu,
    // and resizing to docked desktop closes the compact menu cleanly.
    phone_rt.update(|_, tx| tx.focus("session-session", true));
    settle(&mut phone_rt);
    let p_right = KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    };
    phone_rt.key(p_right.clone());
    settle(&mut phone_rt);
    phone_rt.key_up(p_right);
    assert!(
        phone_rt
            .elements()
            .iter()
            .any(|el| el.focused && el.key.as_deref() == Some("session-actions-session:trigger")),
        "Right from a phone/floating session row must focus its overflow menu trigger"
    );
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    phone_rt.key(enter.clone());
    settle(&mut phone_rt);
    phone_rt.key_up(enter);
    assert!(
        phone_rt.find("session-actions-session:menu").is_some(),
        "Enter on the focused overflow trigger must open the session action menu"
    );
    phone_rt.set_viewport((1280.0, 800.0), 1.0);
    settle(&mut phone_rt);
    phone_rt.update(|s, tx| {
        let _ = crate::launcher::poll(s, tx);
        let _ = crate::launcher::poll_session_menu(s, tx);
    });
    settle(&mut phone_rt);
    assert!(
        phone_rt.find("session-actions-session:menu").is_none()
            && phone_rt
                .state
                .screen
                .launcher()
                .and_then(|l| l.open_session_menu.as_ref())
                .is_none(),
        "switching from compact floating drawer to docked desktop must dismiss the open overflow menu"
    );

    // Bloquant #1: creation_uncertain must keep Retry visible even after l.error clears.
    let mut uncertain = ready_project_state();
    if let Some(l) = uncertain.screen.launcher_mut() {
        l.error = None;
        l.creation_uncertain = true;
    }
    let mut uncertain_rt = Runtime::new(uncertain, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut uncertain_rt);
    assert!(
        uncertain_rt.find("refresh-sessions").is_some(),
        "Retry button must stay visible while creation_uncertain is set so the user can reconcile"
    );
}
