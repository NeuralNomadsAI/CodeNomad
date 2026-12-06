use crate::{Phase, State, gallery::shell::fixture, init, strings};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

fn english(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("en", || crate::view(s, cx))
}

fn hebrew(s: &State, cx: &mut Cx<State>) -> El {
    strings::with_locale("he", || crate::view(s, cx))
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
}

fn project_state(model: serde_json::Value) -> State {
    let mut s = init();
    fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    s.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::opened(&mut s, &project);
    s.phase = Phase::Ready;
    s.chat_title = "Short conversation".into();
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m-1",
            "type": "assistant",
            "time": { "completed": 1 },
            "tokens": { "input": 18, "output": 10 },
            "cost": 0.0,
            "content": [{ "type": "text", "text": "Reply" }]
        }))
        .unwrap()
        .into(),
    );
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let mut agent = crate::agent::Ui::new(crate::agent::start(backend, s.wake.clone()));
    agent.current = Some(model);
    s.agent = Some(agent);
    s
}

#[test]
fn conversation_header_renders_context_meter_and_connection_status_in_light_and_dark() {
    let inspect = |dark: bool| {
        let model = json!({
            "id": "model-a",
            "providerID": "provider-a",
            "limit": { "input": 64000, "context": 128000 }
        });
        let mut rt = Runtime::new(
            project_state(model),
            english,
            (1280.0, 800.0),
            Env::new(dark, 1.0),
        );
        settle(&mut rt);

        let elements = rt.elements();
        let header = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("session-header"))
            .expect("session-header mounted");
        assert_eq!(header.radius, 0.0, "session-header must stay square");
        assert!(
            header.fill.a > 0.0,
            "session-header must paint surface fill"
        );

        // limit.input takes precedence over limit.context like Solid session-info.ts.
        let meter = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("context-meter"))
            .expect("context-meter mounted for active conversation");
        assert!(
            meter.help.as_deref().is_some_and(|tip| tip.contains("28")
                && tip.contains("64,000")
                && tip.contains('%')),
            "context-meter tooltip must prefer limit.input and include percentage: {:?}",
            meter.help
        );

        let meter_values = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("context-meter-values"))
            .expect("context-meter-values mounted");
        assert!(
            meter_values.radius > 0.0,
            "context-meter-values chip uses chip radius"
        );
        assert_eq!(
            meter_values.fill.a, 0.0,
            "context-meter-values uses transparent background like Solid"
        );
        let values_prefix = format!("{}/", meter_values.path);
        let values_text: Vec<&str> = elements
            .iter()
            .filter(|el| el.path.starts_with(&values_prefix))
            .filter_map(|el| el.text.as_deref())
            .collect();
        assert!(
            values_text.contains(&"28") && values_text.contains(&"64K"),
            "context meter must display compact used and preferred input limit: {values_text:?}"
        );

        // When non-zero usage is small (28/64000 < 0.001), sector stays omitted; bumping usage draws it.
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("context-meter-sector")),
            "negligible ratio must leave dial track empty"
        );

        let conn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("connection-status"))
            .expect("connection-status mounted");
        assert_eq!(conn.role, "img");
        assert_eq!(conn.label.as_deref(), Some("Connected"));
        assert_eq!(conn.help.as_deref(), Some("Connected"));
        let ready_dot = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("connection-status-dot"))
            .expect("connection status dot mounted");
        assert!(ready_dot.fill.a > 0.0, "connected dot must be painted");

        // When left sidebar is open, duplicate centered chat-title stays hidden like Solid.
        assert!(
            elements
                .iter()
                .all(|el| el.key.as_deref() != Some("chat-title")),
            "chat-title must not duplicate the open left session sidebar"
        );

        // Collapsing left sidebar reveals accessible chat-title heading in center.
        let (tx_x, tx_y) = rt.find("sessions-panel-toggle").expect("left toggle");
        rt.pointer_down(tx_x, tx_y);
        rt.pointer_up(tx_x, tx_y);
        settle(&mut rt);
        let collapsed = rt.elements();
        let title = collapsed
            .iter()
            .find(|el| el.key.as_deref() == Some("chat-title"))
            .expect("chat-title appears when left sidebar is collapsed");
        assert_eq!(title.role, "heading");
        assert_eq!(title.text.as_deref(), Some("Short conversation"));

        // Reconnecting and Failed use distinct semantic status dot colors; Failed mounts retry.
        rt.update(|s, _| {
            s.phase = Phase::Reconnecting;
        });
        settle(&mut rt);
        let reconnecting_dot = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("connection-status-dot"))
            .expect("reconnecting dot mounted");
        assert!(reconnecting_dot.fill.a > 0.0);
        assert_ne!(
            reconnecting_dot.fill, ready_dot.fill,
            "reconnecting dot must differ from connected dot (dark={dark})"
        );

        rt.update(|s, _| {
            s.phase = Phase::Failed;
        });
        settle(&mut rt);
        let failed = rt.elements();
        let failed_conn = failed
            .iter()
            .find(|el| el.key.as_deref() == Some("connection-status"))
            .expect("connection-status stays mounted on failure");
        assert_eq!(failed_conn.label.as_deref(), Some("Disconnected"));
        let failed_dot = failed
            .iter()
            .find(|el| el.key.as_deref() == Some("connection-status-dot"))
            .expect("error status dot mounted");
        assert!(failed_dot.fill.a > 0.0);
        assert_ne!(
            failed_dot.fill, ready_dot.fill,
            "disconnected dot must differ from connected dot (dark={dark})"
        );
        assert_ne!(
            failed_dot.fill, reconnecting_dot.fill,
            "disconnected dot must differ from reconnecting dot (dark={dark})"
        );
        assert!(
            failed
                .iter()
                .any(|el| el.key.as_deref() == Some("connection-retry") && el.role == "button"),
            "connection-retry button must appear on Phase::Failed"
        );

        (
            header.fill,
            ready_dot.fill,
            reconnecting_dot.fill,
            failed_dot.fill,
        )
    };

    let (light_header, light_ready, light_pending, light_error) = inspect(false);
    let (dark_header, dark_ready, dark_pending, dark_error) = inspect(true);
    assert_ne!(
        light_header, dark_header,
        "session-header surface must adapt between light and dark themes"
    );
    assert_eq!(light_ready, dark_ready);
    assert_eq!(light_pending, dark_pending);
    assert_eq!(light_error, dark_error);
}

#[test]
fn production_model_reference_without_limit_renders_used_tokens_and_placeholder_avail() {
    // Mirrors session.data.model from agent_api.rs ({id, providerID} without limit).
    let model = json!({ "id": "fixture", "providerID": "fixture" });
    let mut rt = Runtime::new(
        project_state(model),
        english,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);

    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"28") && values_text.contains(&"--"),
        "model ref without limit must show used tokens and -- avail: {values_text:?}"
    );
    assert!(
        elements
            .iter()
            .all(|el| el.key.as_deref() != Some("context-meter-sector")),
        "missing limit must keep dial ring empty"
    );
}

#[test]
fn narrow_phone_header_collapses_density_and_stays_inside_toggle_bounds() {
    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "context": 100000 }
    });
    let mut s = project_state(model);
    s.messages.clear();
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m-1",
            "type": "assistant",
            "time": { "completed": 1 },
            "tokens": { "input": 32000, "output": 1000 },
            "cost": 0.0,
            "content": [{ "type": "text", "text": "Reply" }]
        }))
        .unwrap()
        .into(),
    );
    let mut rt = Runtime::new(s, english, (360.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let header = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-header"))
        .expect("session-header mounted on 360px viewport");
    let left_toggle = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("sessions-panel-toggle"))
        .expect("left toggle mounted");
    let right_toggle = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel-toggle"))
        .expect("right toggle mounted");
    assert!(
        elements
            .iter()
            .any(|el| el.key.as_deref() == Some("context-meter-sector")),
        "33% usage must paint proportional SVG sector"
    );
    assert!(
        elements
            .iter()
            .all(|el| el.key.as_deref() != Some("context-meter-values")),
        "360px phone width must collapse context meter to dial-only density"
    );
    let min_x = left_toggle.rect[0] + left_toggle.rect[2] - 0.5;
    let max_x = right_toggle.rect[0] + 0.5;
    for key in ["context-meter", "connection-status"] {
        let item = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} must stay mounted at 360px"));
        assert!(
            item.rect[0] >= min_x && item.rect[0] + item.rect[2] <= max_x,
            "{key} ({:?}) must stay between left ({min_x}) and right ({max_x}) toggles inside header ({:?})",
            item.rect,
            header.rect
        );
    }
}

#[test]
fn right_panel_bordered_tabs_distinguish_active_and_inactive_in_light_dark_and_rtl() {
    let inspect = |dark: bool| {
        let model = json!({ "id": "fixture", "providerID": "fixture" });
        let mut rt = Runtime::new(
            project_state(model),
            english,
            (1280.0, 800.0),
            Env::new(dark, 1.0),
        );
        settle(&mut rt);

        let elements = rt.elements();
        let tablist = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tabs"))
            .expect("right-panel-tabs mounted");
        assert_eq!(tablist.role, "tablist");

        let tab0 = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
            .expect("Status tab mounted");
        let tab1 = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("right-panel-tab-files"))
            .expect("Files tab mounted");
        assert_eq!(tab0.role, "tab");
        assert_eq!(tab1.role, "tab");
        assert_eq!(tab0.radius, 0.0, "active right-panel tab must stay square");
        assert_eq!(
            tab1.radius, 0.0,
            "inactive right-panel tab must stay square"
        );
        assert!(tab0.fill.a > 0.0 && tab1.fill.a > 0.0);
        assert_ne!(
            tab0.fill, tab1.fill,
            "active and inactive right-panel tabs must have distinct surfaces (dark={dark})"
        );
        assert!(
            tab0.rect[0] + tab0.rect[2] <= tab1.rect[0] + 0.5,
            "LTR tabs must sit side by side without overlap: {:?} vs {:?}",
            tab0.rect,
            tab1.rect
        );

        let tab_ink = |path: &str| {
            let prefix = format!("{path}/");
            elements
                .iter()
                .find(|el| el.path.starts_with(&prefix) && el.text_color.is_some())
                .and_then(|el| el.text_color)
                .expect("tab label ink")
        };
        let active_ink = tab_ink(&tab0.path);
        let inactive_ink = tab_ink(&tab1.path);
        assert_ne!(
            active_ink, inactive_ink,
            "active and inactive tab labels must use distinct contrast ink (dark={dark})"
        );

        // Keyboard Space on focused Files tab activates it.
        rt.update(|_, tx| tx.focus("right-panel-tab-files", true));
        settle(&mut rt);
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        settle(&mut rt);
        assert!(
            crate::workspace::files_tab(&rt.state),
            "Space key must activate focused right-panel tab"
        );

        // SH38: ArrowLeft / ArrowRight / Home / End navigate and activate right-panel tabs.
        rt.key(KeyEvent {
            key: Key::Left,
            mods: Mods::default(),
        });
        settle(&mut rt);
        assert!(
            !crate::workspace::files_tab(&rt.state),
            "SH38: ArrowLeft from Files tab must activate Status tab"
        );
        assert_eq!(
            rt.presented_focus_key(),
            Some("right-panel-tab-status"),
            "SH38: ArrowLeft must move keyboard focus to Status tab"
        );
        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        });
        settle(&mut rt);
        assert!(
            crate::workspace::files_tab(&rt.state),
            "SH38: ArrowRight from Status tab must activate Files tab"
        );
        assert_eq!(
            rt.presented_focus_key(),
            Some("right-panel-tab-files"),
            "SH38: ArrowRight must move keyboard focus to Files tab"
        );
        rt.key(KeyEvent {
            key: Key::Home,
            mods: Mods::default(),
        });
        settle(&mut rt);
        assert_eq!(
            rt.presented_focus_key(),
            Some("right-panel-tab-status"),
            "SH38: Home must focus and activate first right-panel tab"
        );
        rt.key(KeyEvent {
            key: Key::End,
            mods: Mods::default(),
        });
        settle(&mut rt);
        assert_eq!(
            rt.presented_focus_key(),
            Some("right-panel-tab-files"),
            "SH38: End must focus and activate last right-panel tab"
        );

        (tab0.fill, tab1.fill, active_ink)
    };

    let (light_active, light_inactive, light_ink) = inspect(false);
    let (dark_active, dark_inactive, dark_ink) = inspect(true);
    assert_ne!(
        light_active, dark_active,
        "active tab fill must adapt across themes"
    );
    assert_ne!(
        light_inactive, dark_inactive,
        "inactive tab fill must adapt across themes"
    );
    assert_ne!(
        light_ink, dark_ink,
        "active tab text ink must adapt across themes"
    );

    // Hebrew RTL root renders tab 0 on the right of tab 1 without overlap.
    let mut rtl_rt = Runtime::new(
        project_state(json!({ "id": "fixture", "providerID": "fixture" })),
        hebrew,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    settle(&mut rtl_rt);
    let rtl_elements = rtl_rt.elements();
    let rtl_tab0 = rtl_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-status"))
        .expect("RTL tab 0 mounted");
    let rtl_tab1 = rtl_elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tab-files"))
        .expect("RTL tab 1 mounted");
    assert!(
        rtl_tab1.rect[0] + rtl_tab1.rect[2] <= rtl_tab0.rect[0] + 0.5,
        "RTL tab 0 must sit to the right of tab 1 without overlap: {:?} vs {:?}",
        rtl_tab0.rect,
        rtl_tab1.rect
    );
}

#[test]
fn open_project_without_session_displays_zero_used_and_placeholder_available() {
    let mut s = init();
    fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    s.workspace = Some(crate::workspace::Ui::new());
    crate::workspace::opened(&mut s, &project);
    s.phase = Phase::Ready;
    s.chat_title.clear();
    s.messages.clear();
    s.agent = None;

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let meter = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter"))
        .expect("context-meter must appear for an open project even before selecting a session");
    assert!(meter.help.is_some());
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"0") && values_text.contains(&"--"),
        "idle project header must show 0 used and -- available: {values_text:?}"
    );
}

#[test]
fn desktop_header_opens_message_content_popover_inside_conversation_bounds() {
    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "input": 64000 }
    });
    let mut rt = Runtime::new(
        project_state(model),
        english,
        (1280.0, 800.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);

    let path_of = |rt: &Runtime<State>, key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .map(|el| el.path)
            .expect("element mounted")
    };
    let header_path_before = path_of(&rt, "session-header");
    let sidebar_path_before = path_of(&rt, "sessions-panel");

    let (x, y) = rt
        .find("transcript-filters-trigger")
        .expect("header Message content icon trigger must be mounted on desktop");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);

    assert_eq!(
        path_of(&rt, "session-header"),
        header_path_before,
        "opening a header popover must preserve shell element paths"
    );
    assert_eq!(
        path_of(&rt, "sessions-panel"),
        sidebar_path_before,
        "opening a header popover must preserve sidebar scroll identity"
    );

    let elements = rt.elements();
    let sidebar = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("sessions-panel"))
        .expect("sessions-panel mounted");
    let header = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-header"))
        .expect("session-header mounted");
    let right_panel = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel"))
        .expect("right-panel mounted");
    let popup = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("transcript-filters"))
        .expect("transcript-filters popover opened from header icon");
    assert!(
        header.rect[0] + header.rect[2] <= right_panel.rect[0] + 1.0,
        "opening popover must not widen center header ({:?}) past right panel ({:?})",
        header.rect,
        right_panel.rect
    );
    assert!(
        popup.rect[0] >= sidebar.rect[0] + sidebar.rect[2] - 1.0
            && popup.rect[0] + popup.rect[2] <= right_panel.rect[0] + 1.0,
        "Message content popover ({:?}) must stay inside conversation bounds [{}, {}]",
        popup.rect,
        sidebar.rect[0] + sidebar.rect[2],
        right_panel.rect[0]
    );

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.find("transcript-filters").is_none(),
        "Escape must close the Message content popover"
    );
    assert_eq!(
        path_of(&rt, "session-header"),
        header_path_before,
        "closing a header popover must preserve shell element paths"
    );
}

#[test]
fn mobile_header_uses_two_rows_and_overflow_menu_opens_filters_and_search() {
    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "context": 100000 }
    });
    let mut s = project_state(model);
    crate::timeline::search::fixture_scope_open(
        &mut s,
        Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap()),
        false,
    );
    let mut rt = Runtime::new(s, english, (411.0, 914.0), Env::new(true, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let meter = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter"))
        .expect("context-meter mounted on row 1");
    let title = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("chat-title"))
        .expect("chat-title mounted on row 2");
    assert!(
        title.rect[1] >= meter.rect[1] + meter.rect[3] - 2.0,
        "mobile title ({:?}) must sit on row 2 below row 1 controls ({:?})",
        title.rect,
        meter.rect
    );
    assert!(
        rt.find("transcript-filters-trigger").is_none(),
        "desktop inline filter icon must collapse into overflow menu on mobile"
    );

    let (mx, my) = rt
        .find("session-header-actions-menu")
        .expect("overflow menu trigger mounted on mobile header");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_some());

    let (fx, fy) = rt
        .find("header-menu-transcript-filters")
        .expect("Message content entry listed in mobile overflow menu");
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_none());
    let popup = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("transcript-filters"))
        .expect("Message content popover opened from overflow menu");
    assert!(
        popup.rect[0] >= 0.0 && popup.rect[0] + popup.rect[2] <= 411.5,
        "mobile Message content popover ({:?}) must fit inside 411px viewport",
        popup.rect
    );

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(rt.find("transcript-filters").is_none());

    let (mx, my) = rt.find("session-header-actions-menu").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    settle(&mut rt);
    let (sx, sy) = rt
        .find("header-menu-history-search")
        .expect("Search entry listed in mobile overflow menu");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    settle(&mut rt);
    assert!(rt.find("history-search").is_some());

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(rt.find("history-search").is_none());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("session-header-actions-menu") && el.focused),
        "closing history search on mobile must return focus to the overflow menu trigger"
    );
}

#[test]
fn context_meter_resolves_catalog_model_limit_and_never_falls_back_to_cumulative_session_usage() {
    // Production /api/session/{id} returns model without limit and cumulative lifetime session tokens.
    let model = json!({
        "id": "claude-fable-5-2",
        "providerID": "claude-agent",
        "variant": "high"
    });
    let mut s = project_state(model);
    s.messages.clear();
    if let Some(agent) = s.agent.as_mut() {
        agent.usage = Some(crate::content::Usage {
            input: 668_549,
            output: 1_843_682,
            reasoning: 775_748,
            cache_read: 1_390_046_470,
            cache_write: 30_345_125,
            cost: 0.0,
        });
        agent.models = vec![crate::agent_api::Model {
            reference: json!({
                "id": "claude-fable-5-2",
                "providerID": "claude-agent",
                "variant": "high"
            }),
            label: "claude-agent · Fable 5.2 · high".into(),
            included: true,
            limit: Some(crate::agent_api::ModelLimit {
                input: None,
                context: Some(1_000_000),
                output: Some(0),
            }),
        }];
    }

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"0") && values_text.contains(&"1.0M"),
        "before history loads, context meter must show 0 used (not cumulative 1.4B) and 1.0M catalog limit: {values_text:?}"
    );

    // Once history loads, context meter reflects the last non-zero assistant step (ignoring trailing 0-token step).
    rt.update(|state, _| {
        state.messages.push(
            crate::history::decode_message(&json!({
                "id": "m-prev",
                "type": "assistant",
                "time": { "completed": 1 },
                "tokens": { "input": 100_000, "output": 14_000, "cache": { "read": 350_000, "write": 0 } },
                "cost": 0.0,
                "content": [{ "type": "text", "text": "Previous reply" }]
            }))
            .unwrap()
            .into(),
        );
        state.messages.push(
            crate::history::decode_message(&json!({
                "id": "m-live",
                "type": "assistant",
                "tokens": { "input": 0, "output": 0 },
                "cost": 0.0,
                "content": []
            }))
            .unwrap()
            .into(),
        );
    });
    settle(&mut rt);

    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"464K") && values_text.contains(&"1.0M"),
        "loaded history must display 464K used and 1.0M available: {values_text:?}"
    );
}

#[test]
fn resizing_between_desktop_and_mobile_reanchors_filters_and_drops_overflow_modal() {
    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "context": 100000 }
    });
    let s = project_state(model);
    let mut rt = Runtime::new(s, english, (411.0, 914.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Open overflow menu on mobile, then resize to desktop: no invisible modal should stay mounted.
    let (mx, my) = rt.find("session-header-actions-menu").unwrap();
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_some());

    rt.set_viewport((1280.0, 800.0), 1.0);
    settle(&mut rt);
    assert!(
        rt.find("session-header-actions-popover").is_none(),
        "overflow menu modal must unmount when resizing from mobile to desktop"
    );
    assert!(
        rt.find("transcript-filters-trigger").is_some(),
        "desktop Message content trigger must be interactive immediately after resize"
    );

    // Open Message content on desktop, resize to mobile -> re-anchored visibly under overflow trigger.
    let (fx, fy) = rt.find("transcript-filters-trigger").unwrap();
    rt.pointer_down(fx, fy);
    rt.pointer_up(fx, fy);
    settle(&mut rt);
    assert!(rt.find("transcript-filters").is_some());

    rt.set_viewport((411.0, 914.0), 1.0);
    settle(&mut rt);
    let mobile_popup = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("transcript-filters"))
        .expect("Message content popover must remain mounted after desktop->mobile resize");
    assert!(
        mobile_popup.rect[2] > 100.0
            && mobile_popup.rect[3] > 100.0
            && mobile_popup.rect[0] >= 0.0
            && mobile_popup.rect[0] + mobile_popup.rect[2] <= 411.5,
        "re-anchored mobile popover ({:?}) must stay visible inside 411px viewport",
        mobile_popup.rect
    );

    // Resize back to desktop -> re-anchored visibly inside conversation bounds.
    rt.set_viewport((1280.0, 800.0), 1.0);
    settle(&mut rt);
    let elements = rt.elements();
    let header = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-header"))
        .unwrap();
    let desktop_popup = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("transcript-filters"))
        .expect("Message content popover must remain mounted after mobile->desktop resize");
    assert!(
        desktop_popup.rect[2] > 100.0
            && desktop_popup.rect[3] > 100.0
            && desktop_popup.rect[0] >= header.rect[0] - 0.5
            && desktop_popup.rect[0] + desktop_popup.rect[2]
                <= header.rect[0] + header.rect[2] + 0.5,
        "re-anchored desktop popover ({:?}) must stay inside conversation header ({:?})",
        desktop_popup.rect,
        header.rect
    );
}

#[test]
fn mobile_overflow_menu_keyboard_opens_and_focuses_first_and_last_items() {
    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "context": 100000 }
    });
    let s = project_state(model);
    let mut rt = Runtime::new(s, english, (411.0, 914.0), Env::new(true, 1.0));
    settle(&mut rt);

    rt.update(|_, tx| tx.focus("session-header-actions-menu", true));
    settle(&mut rt);
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-command-palette") && el.focused),
        "Down arrow on overflow trigger must focus first menuitem"
    );

    // Arrow navigation inside the open menu moves across items and wraps around.
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-transcript-filters") && el.focused),
        "Down arrow inside open overflow menu must advance focus to next menuitem"
    );
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-rename-tab") && el.focused),
        "Down arrow inside open overflow menu must advance focus to last menuitem"
    );
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-command-palette") && el.focused),
        "Down arrow from last menuitem must wrap focus to first menuitem"
    );

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_none());

    rt.update(|_, tx| tx.focus("session-header-actions-menu", true));
    settle(&mut rt);
    rt.key(KeyEvent {
        key: Key::Up,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(rt.find("session-header-actions-popover").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-rename-tab") && el.focused),
        "Up arrow on overflow trigger must focus last available menuitem"
    );

    // Activating Command palette from the mobile overflow menu must return focus to the overflow trigger on Escape.
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("header-menu-command-palette") && el.focused),
        "Down arrow from last menuitem wraps to Command palette"
    );
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.find("command-palette-query").is_some(),
        "Enter on Command palette item must open Command palette"
    );
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    settle(&mut rt);
    assert!(
        rt.find("command-palette-query").is_none(),
        "Escape must close Command palette"
    );
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("session-header-actions-menu") && el.focused),
        "closing Command palette opened from mobile overflow menu must return focus to session-header-actions-menu"
    );
}

#[test]
fn parked_reader_failure_with_online_stream_leaves_connecting_phase() {
    use crate::transport::Event;
    let model = json!({ "id": "m", "providerID": "p" });
    let mut s = project_state(model);
    s.incoming = None;
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_1"));
    agent.online = true;
    agent.known = true;
    agent.running = false;
    s.agent = Some(agent);
    let (reader, lane) = crate::chat::reader::Reader::fixture_open();
    s.reader = Some(reader);
    s.phase = Phase::Loading;
    s.stream_offline = true;
    s.conversation_stream_connected = true;
    lane.events.try_send((0, 0, Event::Failed)).unwrap();
    assert!(crate::chat::events::poll_chat(&mut s, 16));
    assert!(s.history_error);
    assert!(!s.stream_offline);
    assert!(
        s.phase == Phase::Ready,
        "parked reader failure while SSE stream and agent are online must not stay stuck on Connecting"
    );
}

#[test]
fn french_context_meter_uses_dot_decimal_like_solid_and_launcher_resets_stale_session() {
    fn french(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("fr", || crate::view(s, cx))
    }

    let model = json!({
        "id": "claude-opus",
        "providerID": "anthropic",
        "limit": { "context": 1_000_000 }
    });
    let mut s = project_state(model);
    s.messages.clear();
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m-fr",
            "type": "assistant",
            "time": { "completed": 1 },
            "tokens": { "input": 779_000, "output": 0 },
            "cost": 0.0,
            "content": [{ "type": "text", "text": "Réponse" }]
        }))
        .unwrap()
        .into(),
    );

    let mut rt = Runtime::new(s, french, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"779K") && values_text.contains(&"1.0M"),
        "P0-1: French context meter must match Solid formatTokenTotal (`779K` / `1.0M` with ASCII dot): {values_text:?}"
    );
    assert!(
        !values_text.iter().any(|text| text.contains(',')),
        "P0-1: compact M value must not use locale comma: {values_text:?}"
    );

    // New empty session on the same model reports 0 used and the model limit (never stale tokens).
    rt.update(|state, _| {
        state.messages.clear();
    });
    settle(&mut rt);
    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted on new session");
    let prefix = format!("{}/", meter_values.path);
    let empty_values: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        empty_values.contains(&"0") && empty_values.contains(&"1.0M"),
        "P0-1: fresh session must display 0 / 1.0M: {empty_values:?}"
    );
}

#[test]
fn wp2_header_icons_order_matches_legacy_palette_search_globe_filters() {
    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "context": 100000 }
    });
    let mut s = project_state(model);
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "project".into();
    backend.session = "ses_wp2".into();
    crate::workspace::bound(&mut s, &backend);
    s.transcript_display
        .bind(&backend.base, &backend.workspace, &backend.session);
    // Attach a reader and timeline backend so history-search trigger mounts alongside palette, globe, and filters.
    let (reader, _lane) = crate::chat::reader::Reader::fixture_open();
    s.reader = Some(reader);
    crate::timeline::search::fixture_scope_open(&mut s, Some(backend.clone()), false);

    // 1. Desktop header order: palette < search < globe < filters.
    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);
    let x = |key: &str| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("desktop header must mount {key}"))
            .rect[0]
    };
    let palette_x = x("command-palette-toggle");
    let search_x = x("history-search-toggle");
    let globe_x = x("session-preview-toggle");
    let filters_x = x("transcript-filters-trigger");
    assert!(
        palette_x < search_x && search_x < globe_x && globe_x < filters_x,
        "WP2 desktop order must be palette ({palette_x}) < search ({search_x}) < globe ({globe_x}) < filters ({filters_x})"
    );

    // 2. Narrow overflow menu order: palette -> search -> globe -> filters -> rename.
    rt.set_viewport((411.0, 914.0), 1.0);
    settle(&mut rt);
    rt.update(|_, tx| tx.focus("session-header-actions-menu", true));
    settle(&mut rt);
    let mut focused_sequence = Vec::new();
    for _ in 0..5 {
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        settle(&mut rt);
        let focused = rt
            .elements()
            .into_iter()
            .find(|el| el.focused)
            .and_then(|el| el.key)
            .expect("overflow menu item focused");
        focused_sequence.push(focused);
    }
    assert_eq!(
        focused_sequence,
        vec![
            "header-menu-command-palette",
            "header-menu-history-search",
            "header-menu-web-preview",
            "header-menu-transcript-filters",
            "header-menu-rename-tab",
        ],
        "WP2 overflow menu order must match Legacy (palette, search, globe, filters, rename)"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn tr27_returning_to_visited_session_keeps_cached_messages_gauge_and_connected_indicator() {
    fn french(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("fr", || crate::view(s, cx))
    }

    let model = json!({
        "id": "claude-opus",
        "providerID": "anthropic",
        "limit": { "context": 1_000_000 }
    });
    let mut s = project_state(model);
    let (attested, _server_hold) = crate::platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let backend = http.backend.clone();
        let (hold, live) = codenomad_client::bounded::<()>(1);
        crate::platform::spawn(async move {
            while let Some(mut req) =
                codenomad_client::runtime::until_closed(&hold, http.accept()).await
            {
                let hold = hold.clone();
                crate::platform::spawn(async move {
                    let path = req
                        .header
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .and_then(|raw| raw.split('?').next())
                        .unwrap_or("");
                    if path == "/api/meta" {
                        let _ = req
                            .try_reply(
                                200,
                                json!({"apiContract":1,"serverId":"header-cache","capabilities":["history-prefetch"]}),
                            )
                            .await;
                    } else if path == "/api/events" {
                        req.send_open(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"owned\",\"status\":\"connected\"}\n\n",
                        )
                        .await;
                        codenomad_client::runtime::until_closed(
                            &hold,
                            std::future::pending::<()>(),
                        )
                        .await;
                    } else {
                        codenomad_client::runtime::until_closed(
                            &hold,
                            std::future::pending::<()>(),
                        )
                        .await;
                    }
                });
            }
        });
        backend.attest_server().await.unwrap();
        (backend, live)
    });
    let backend_a = crate::backend::Backend {
        workspace: "header-windows".into(),
        session: "ses_android".into(),
        session_directory: Some("/repo".into()),
        ..attested
    };
    let backend_b = crate::backend::Backend {
        session: "ses_other".into(),
        ..backend_a.clone()
    };
    crate::workspace::bound(&mut s, &backend_a);
    s.transcript_display
        .bind(&backend_a.base, &backend_a.workspace, &backend_a.session);
    s.messages.clear();
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "m-android-1",
            "type": "assistant",
            "time": { "completed": 1 },
            "tokens": { "input": 779_000, "output": 0 },
            "cost": 0.0,
            "content": [{ "type": "text", "text": "Rune android history" }]
        }))
        .unwrap()
        .into(),
    );
    let stamp = "a".repeat(64);
    let fence = backend_a.history_fence();
    let scope = crate::chat::session_cache::Scope::new(&backend_a, "/repo", &stamp).unwrap();
    let (mut reader, _lane) = crate::chat::reader::Reader::fixture_open();
    reader.install(false);
    reader.snapshot_scope = Some(Box::new((scope, fence.clone())));
    s.reader = Some(reader);

    let mut rt = Runtime::new(s, french, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Switch A -> B: captures A's display snapshot and keeps header connected while B loads.
    rt.update(|state, tx| {
        crate::launcher::bind_restored_for_test(
            state,
            backend_b.clone(),
            "Other session".into(),
            "root",
            None,
            tx,
        );
    });
    settle(&mut rt);
    assert!(rt.state.phase == Phase::Loading);
    assert!(rt.state.messages.is_empty());

    // Simulate B settling as Ready with its own message, then return B -> A.
    rt.update(|state, _| {
        state.phase = Phase::Ready;
        state.loading_from_connected_workspace = false;
        state.messages.push(
            crate::history::decode_message(&json!({
                "id": "m-other-1",
                "type": "assistant",
                "time": { "completed": 2 },
                "tokens": { "input": 10_000, "output": 0 },
                "cost": 0.0,
                "content": [{ "type": "text", "text": "Other content" }]
            }))
            .unwrap()
            .into(),
        );
    });
    rt.update(|state, tx| {
        crate::launcher::bind_restored_for_test(
            state,
            backend_a.clone(),
            "Rune android".into(),
            "root",
            Some((fence, stamp)),
            tx,
        );
    });
    settle(&mut rt);

    // While Phase::Loading awaits authoritative ReaderSync:
    // 1. Thread is immediately populated from the bounded display snapshot (no empty flash).
    assert!(rt.state.phase == Phase::Loading);
    assert_eq!(rt.state.messages.len(), 1);
    assert_eq!(rt.state.messages[0].id, "m-android-1");

    // 2. Context meter immediately shows 779K / 1.0M instead of 0 / 1.0M.
    let elements = rt.elements();
    let meter_values = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("context-meter-values"))
        .expect("context-meter-values mounted");
    let prefix = format!("{}/", meter_values.path);
    let values_text: Vec<&str> = elements
        .iter()
        .filter(|el| el.path.starts_with(&prefix))
        .filter_map(|el| el.text.as_deref())
        .collect();
    assert!(
        values_text.contains(&"779K") && values_text.contains(&"1.0M"),
        "TR27 return must preserve cached 779K / 1.0M gauge while loading: {values_text:?}"
    );

    // 3. Header connection status stays "Connecté" (never flashes "Connexion...").
    let conn = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("connection-status"))
        .expect("connection-status mounted");
    assert_eq!(
        conn.label.as_deref(),
        Some("Connecté"),
        "TR27 live-workspace session return must stay Connecté instead of flashing Connexion..."
    );
    assert_eq!(conn.help.as_deref(), Some("Connecté"));
    let tree = rt.accessibility_json().to_string();
    assert!(
        !tree.contains("Connexion..."),
        "TR27 live-workspace session return must not flash Connexion...: {tree}"
    );
}

#[test]
fn ba27_ba28_fixed_60px_header_with_closed_sidebar_long_title_and_narrow_overflow() {
    fn french(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("fr", || crate::view(s, cx))
    }

    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "context": 100000 }
    });
    let mut s = project_state(model);
    s.chat_title = "M#12 · portage vers Rune".into();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "project".into();
    backend.session = "ses_m12".into();
    crate::workspace::bound(&mut s, &backend);
    crate::timeline::search::fixture_scope_open(&mut s, Some(backend), false);
    // Close the left sidebar so the active title displays inside the session header alongside the open right panel.
    s.shell.preferred[0] = 300.0;
    s.shell.preferred[1] = 360.0;

    let mut rt = Runtime::new(s, french, (1280.0, 720.0), Env::new(true, 1.0));
    settle(&mut rt);
    // Toggle left panel closed.
    let (lx, ly) = rt.find("sessions-panel-toggle").expect("left toggle");
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    settle(&mut rt);

    let elements = rt.elements();
    let session_header = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("session-header"))
        .expect("session-header mounted");
    let right_tabs = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel-tabs"))
        .expect("right-panel-tabs mounted");
    let title = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("chat-title"))
        .expect("chat-title mounted when left sidebar is closed");
    assert!(
        (session_header.rect[3] - 60.0).abs() <= 0.5,
        "BA27/BA28 session-header must stay fixed at 60px even with a long title: {:?}",
        session_header.rect
    );
    assert!(
        ((session_header.rect[1] + session_header.rect[3])
            - (right_tabs.rect[1] + right_tabs.rect[3]))
            .abs()
            <= 1.5
            && right_tabs.rect[1] >= session_header.rect[1] - 0.5,
        "BA28 right-panel tabs must sit on the same horizontal 60px header band as session-header: center={:?} right_tabs={:?}",
        session_header.rect,
        right_tabs.rect
    );
    assert!(
        title.rect[1] + title.rect[3] <= session_header.rect[1] + session_header.rect[3] + 0.5,
        "BA27 title must stay inside the 60px header band: title={:?} header={:?}",
        title.rect,
        session_header.rect
    );

    // Narrow desktop window: header icons collapse into the `…` overflow menu while keeping 60px height.
    rt.set_viewport((860.0, 720.0), 1.0);
    settle(&mut rt);
    let narrow_header = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("session-header"))
        .expect("narrow session-header");
    assert!(
        (narrow_header.rect[3] - 60.0).abs() <= 0.5,
        "BA28 narrow desktop header must stay fixed at 60px: {:?}",
        narrow_header.rect
    );
    assert!(
        rt.find("session-header-actions-menu").is_some(),
        "BA28 narrow desktop header must collapse action icons into overflow button"
    );
    assert!(
        rt.find("transcript-filters-trigger").is_none(),
        "BA28 collapsed narrow desktop header must not duplicate inline filter icon"
    );
}

#[test]
fn ba49_search_and_filter_icons_stay_visible_during_diff_preview() {
    let model = json!({
        "id": "model-a",
        "providerID": "provider-a",
        "limit": { "context": 100000 }
    });
    let mut s = project_state(model);
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "project".into();
    backend.session = "ses_ba49".into();
    crate::workspace::bound(&mut s, &backend);
    crate::timeline::search::fixture_scope_open(&mut s, Some(backend), false);
    crate::git::fixture_open_preview(&mut s);
    assert!(
        crate::git::has_preview(&s),
        "precondition: diff preview must be open"
    );

    let mut rt = Runtime::new(s, english, (1280.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);
    assert!(
        rt.find("history-search-toggle").is_some(),
        "BA49: Search icon must remain visible in session header while a diff preview covers the transcript"
    );
    assert!(
        rt.find("transcript-filters-trigger").is_some(),
        "BA49: Filter icon must remain visible in session header while a diff preview covers the transcript"
    );
}
