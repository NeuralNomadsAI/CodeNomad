use super::*;
use crate::{catalogue, layout};
use rune::{Cx, El};

struct App {
    active: String,
    closed: Vec<String>,
    new: usize,
    locale: &'static str,
}
fn view(s: &App, cx: &mut Cx<App>) -> El {
    layout::render(cx, |_| strip_view(s, false, []))
}
fn strip_view(s: &App, touch: bool, actions: impl IntoIterator<Item = El>) -> El {
    strip(
        touch,
        s.locale,
        &[
            ProjectTab {
                id: "a",
                title: "Alpha",
                help: None,
                kind: TabKind::Server,
                status: Some(Status::Working),
                closable: true,
            },
            ProjectTab {
                id: "b",
                title: "Beta",
                help: None,
                kind: TabKind::SideCar,
                status: Some(Status::Permission),
                closable: true,
            },
        ],
        Some(&s.active),
        |s: &mut App, id, _| s.active = id.into(),
        |s, id, _| s.closed.push(id.into()),
        |s, _| s.new += 1,
        actions,
    )
}
fn runtime(locale: &'static str) -> rune::Runtime<App> {
    let mut rt = rune::Runtime::new(
        App {
            active: "a".into(),
            closed: vec![],
            new: 0,
            locale,
        },
        view,
        (800.0, 120.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    rt
}
fn tap(rt: &mut rune::Runtime<App>, point: (f32, f32)) {
    rt.pointer_down(point.0, point.1);
    rt.pointer_up(point.0, point.1);
    rt.frame(1.0 / 60.0);
}
#[test]
fn web_mirror_keeps_tabs_selected_state_and_sibling_closes() {
    let rt = runtime("fr");
    let items: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    let tablist_label =
        catalogue::message("fr", "instanceShell.rightPanel.customize.tabs").unwrap();
    let tablist_index = items
        .iter()
        .position(|e| e["o"] == "tablist" && e["t"] == tablist_label)
        .unwrap_or_else(|| panic!("missing tablist in web mirror: {}", rt.a11y_json()));
    let inside_tablist = |item: &serde_json::Value| {
        let mut ancestor = item["a"].as_u64().map(|index| index as usize);
        while let Some(index) = ancestor {
            if index == tablist_index {
                return true;
            }
            ancestor = items[index]["a"].as_u64().map(|next| next as usize);
        }
        false
    };
    let tabs: Vec<_> = items.iter().filter(|e| e["o"] == "tab").collect();
    assert_eq!(tabs.len(), 2, "real web mirror: {}", rt.a11y_json());
    assert!(
        tabs.iter().all(|tab| inside_tablist(tab)),
        "tabs must be grouped inside tablist in web mirror: {}",
        rt.a11y_json()
    );
    assert_eq!(tabs.iter().filter(|e| e["se"] == true).count(), 1);
    assert!(
        tabs.iter()
            .any(|e| e["t"] == "Alpha" && e["se"] == true && e["n"] == serde_json::json!([1, 2]))
    );
    assert!(
        tabs.iter()
            .any(|e| e["t"] == "Beta" && e["n"] == serde_json::json!([2, 2]))
    );
    let close = catalogue::message("fr", "instanceTab.actions.close.ariaLabel").unwrap();
    let closes: Vec<_> = items
        .iter()
        .filter(|e| e["k"] == "button" && e["t"] == close)
        .map(|e| e["d"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(closes.len(), 2);
    assert!(closes[0].starts_with("Alpha") && closes[1].starts_with("Beta"));
}
#[test]
fn keyboard_arrows_select_tabs_and_close_remains_a_tab_stop() {
    for (locale, key) in [("en", rune::Key::Right), ("he", rune::Key::Left)] {
        let mut rt = runtime(locale);
        let point = rt.find("t-a").unwrap();
        tap(&mut rt, point);
        rt.key(rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.active, "b", "arrow selection follows tabs");
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("c-a") && e.focusable)
        );
        let mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        assert!(
            mirror
                .iter()
                .any(|e| e["o"] == "tab" && e["t"] == "Beta" && e["se"] == true)
        );
        rt.update(|_, tx| tx.focus("c-a", true));
        rt.frame(1.0 / 60.0);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("c-a") && e.focused),
            "focused: {:?}",
            rt.elements()
                .iter()
                .filter(|e| e.focused)
                .map(|e| &e.path)
                .collect::<Vec<_>>()
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(" ".into()),
            mods: rune::Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.closed, ["a"]);
        assert_eq!(rt.state.active, "b");
    }
}
#[test]
fn real_kit_tabs_dispatch_select_close_and_trailing_new() {
    let mut rt = runtime("fr");
    let point = rt.find("t-b").unwrap();
    tap(&mut rt, point);
    assert_eq!(rt.state.active, "b");
    let close = catalogue::message("fr", "instanceTab.actions.close.ariaLabel").unwrap();
    let button = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.key.as_deref() == Some("c-a") && e.label.as_deref() == Some(close) && e.focusable
        })
        .expect("scoped close button");
    tap(
        &mut rt,
        (
            button.rect[0] + button.rect[2] / 2.0,
            button.rect[1] + button.rect[3] / 2.0,
        ),
    );
    assert_eq!(rt.state.closed, ["a"]);
    let point = rt.find("project-tabs-new").unwrap();
    tap(&mut rt, point);
    assert_eq!(rt.state.new, 1);
}

#[test]
fn temporary_tab_uses_hourglass_and_localized_temporary_description() {
    let mut rt = rune::Runtime::new(
        App {
            active: "temp".into(),
            closed: vec![],
            new: 0,
            locale: "fr",
        },
        |s, cx| {
            layout::render(cx, |_| {
                tab::<App>(
                    s.locale,
                    &ProjectTab {
                        id: "temp",
                        title: "Temporaire · 12:30",
                        help: Some("/tmp/ws"),
                        kind: TabKind::Temporary,
                        status: None,
                        closable: true,
                    },
                    true,
                    true,
                    |_, _, _| {},
                    |_, _, _| {},
                )
            })
        },
        (400.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let items: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    let tab_node = items.iter().find(|e| e["o"] == "tab").unwrap();
    let expected_desc = catalogue::message("fr", "instanceTab.temporary.ariaLabel").unwrap();
    assert_eq!(tab_node["d"], expected_desc);
}

#[test]
fn direction_and_words_follow_the_catalogue() {
    for locale in ["en", "he"] {
        let rt = runtime(locale);
        let a = rt.find("t-a").unwrap().0;
        let b = rt.find("t-b").unwrap().0;
        assert_eq!(a > b, catalogue::direction(locale) == "rtl");
        let elements = rt.elements();
        assert!(elements.iter().any(|e| e.role == "tablist"
            && e.label.as_deref()
                == catalogue::message(locale, "instanceShell.rightPanel.customize.tabs")));
        assert!(
            elements
                .iter()
                .any(|e| e.key.as_deref() == Some("project-tabs-new")
                    && e.label.as_deref()
                        == catalogue::message(locale, "instanceTabs.new.ariaLabel"))
        );
    }
}

#[test]
fn touch_bar_actions_dispatch_separately() {
    fn phone(s: &App, cx: &mut Cx<App>) -> El {
        layout::render(cx, |_| {
            let actions = [
                ("settings", BarAction::Settings),
                ("chat", BarAction::Conversation),
            ]
            .map(|(key, action)| {
                action
                    .button(true, key, move |s: &mut App| s.closed.push(key.into()))
                    .key(key)
            });
            let bell = crate::shell::notices::bell(
                "bell",
                None,
                false,
                true,
                false,
                false,
                |s: &mut App, _| s.closed.push("bell".into()),
            );
            strip_view(s, true, actions.into_iter().chain([bell]))
        })
    }
    let mut rt = rune::Runtime::new(
        App {
            active: "a".into(),
            closed: vec![],
            new: 0,
            locale: "fr",
        },
        phone,
        (390.0, 844.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    for key in [
        "project-tabs-new",
        "settings",
        "chat",
        crate::shell::notices::ANCHOR,
    ] {
        let point = rt.find(key).unwrap();
        tap(&mut rt, point);
    }
    assert_eq!(rt.state.new, 1);
    assert_eq!(rt.state.closed, ["settings", "chat", "bell"]);
}

#[test]
fn bar_actions_activate_by_pointer_and_enter() {
    fn render_bar(s: &App, cx: &mut Cx<App>) -> El {
        catalogue::with_locale(s.locale, || {
            layout::render(cx, |_| {
                let settings_label = catalogue::message(s.locale, "settings.title").unwrap();
                let bell_label = catalogue::message(s.locale, "toastHistory.title").unwrap();
                let remote_label =
                    catalogue::message(s.locale, "instanceTabs.remote.ariaLabel").unwrap();
                let remote_help =
                    catalogue::message(s.locale, "instanceTabs.remote.title").unwrap();
                let settings = BarAction::Settings
                    .button(false, settings_label, |s: &mut App| {
                        s.closed.push("settings".into());
                    })
                    .key("open-preferences");
                let bell = crate::shell::notices::bell(
                    bell_label,
                    None,
                    s.closed.iter().any(|k| k == "bell"),
                    false,
                    false,
                    false,
                    |s: &mut App, _| s.closed.push("bell".into()),
                );
                let remote = BarAction::Remote
                    .button_tx(false, remote_label, remote_help, |s: &mut App, _| {
                        s.closed.push("remote".into())
                    })
                    .key("open-remote-control");
                strip_view(s, false, [settings, bell, remote])
            })
        })
    }
    let mut rt = rune::Runtime::new(
        App {
            active: "a".into(),
            closed: vec![],
            new: 0,
            locale: "en",
        },
        render_bar,
        (900.0, 120.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let settings_pt = rt.find("open-preferences").unwrap();
    tap(&mut rt, settings_pt);
    let bell_pt = rt.find(crate::shell::notices::ANCHOR).unwrap();
    tap(&mut rt, bell_pt);
    rt.update(|_, tx| tx.focus("open-remote-control", true));
    rt.frame(1.0 / 60.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.closed, ["settings", "bell", "remote"]);
}

#[test]
fn middle_click_closes_closable_tab_and_ignores_non_closable_tab() {
    fn view_mixed(s: &App, cx: &mut Cx<App>) -> El {
        layout::render(cx, |_| {
            strip(
                false,
                s.locale,
                &[
                    ProjectTab {
                        id: "locked",
                        title: "Locked",
                        help: None,
                        kind: TabKind::Folder,
                        status: None,
                        closable: false,
                    },
                    ProjectTab {
                        id: "closable",
                        title: "Closable",
                        help: None,
                        kind: TabKind::Folder,
                        status: Some(Status::Idle),
                        closable: true,
                    },
                ],
                Some(&s.active),
                |s: &mut App, id, _| s.active = id.into(),
                |s, id, _| s.closed.push(id.into()),
                |s, _| s.new += 1,
                [],
            )
        })
    }
    let mut rt = rune::Runtime::new(
        App {
            active: "locked".into(),
            closed: vec![],
            new: 0,
            locale: "en",
        },
        view_mixed,
        (800.0, 120.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let locked_pt = rt.find("t-locked").unwrap();
    rt.button_down(locked_pt.0, locked_pt.1, rune::PointerButton::Middle);
    rt.button_up(locked_pt.0, locked_pt.1, rune::PointerButton::Middle);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.closed.is_empty());

    let closable_pt = rt.find("t-closable").unwrap();
    rt.button_down(closable_pt.0, closable_pt.1, rune::PointerButton::Middle);
    rt.button_up(closable_pt.0, closable_pt.1, rune::PointerButton::Middle);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.closed, ["closable"]);
    assert_eq!(rt.state.active, "locked");
}

#[test]
fn compact_picker_handles_selection_close_context_escape_and_rtl() {
    #[derive(Default)]
    struct CompactState {
        strip_state: scroll::TabStripState,
        locale: &'static str,
        active: String,
        open: bool,
        closed: Vec<String>,
        context: Vec<(String, (f32, f32))>,
        new_count: usize,
    }
    fn view_compact(s: &CompactState, cx: &mut Cx<CompactState>) -> El {
        use crate::layout::Layout;
        use std::rc::Rc;
        let tabs = [
            ProjectTab {
                id: "alpha",
                title: "Alpha",
                help: None,
                kind: TabKind::Folder,
                status: Some(Status::Working),
                closable: true,
            },
            ProjectTab {
                id: "beta",
                title: "Beta",
                help: Some("/tmp/cn-temp-path"),
                kind: TabKind::Temporary,
                status: Some(Status::Idle),
                closable: true,
            },
        ];
        let ctx_ids = ["alpha", "beta"];
        let ctx_cb: TabContext<CompactState> =
            Rc::new(|s, id, point, _| s.context.push((id.into(), point)));
        let base = layout::render(cx, |_| {
            compact_bar(CompactBar {
                touch: true,
                locale: s.locale,
                tabs: &tabs,
                active: Some(s.active.as_str()),
                new_help: "New tab",
                skip_tab: false,
                open: s.open,
                on_new_context: None,
                on_active_context: Some((&ctx_ids, ctx_cb.clone())),
                on_toggle: Rc::new(|s: &mut CompactState, _| s.open = !s.open),
                on_new: Rc::new(|s: &mut CompactState, _| s.new_count += 1),
                actions: Vec::new(),
            })
        });
        let mut layers = Vec::new();
        if s.open {
            layout::render(cx, |_| {
                compact_picker_overlay(
                    CompactPicker {
                        state: &s.strip_state,
                        touch: true,
                        locale: s.locale,
                        tabs: &tabs,
                        active: Some(s.active.as_str()),
                        active_close_help: "Close Tab",
                        viewport_width: 390.0,
                        context_ids: &ctx_ids,
                        on_tab_context: Some(ctx_cb),
                        on_close_picker: Rc::new(|s: &mut CompactState, _| s.open = false),
                        on_select: Rc::new(|s: &mut CompactState, id, _| {
                            s.active = id.into();
                            s.open = false;
                        }),
                        on_close: Rc::new(|s: &mut CompactState, id, _| {
                            s.closed.push(id.into());
                            s.open = false;
                        }),
                    },
                    &mut layers,
                );
                rune::el()
            });
        }
        layout::with_overlays(
            rune::col()
                .key("application-shell")
                .full_width()
                .full_height()
                .child(base),
            layers,
        )
    }

    let tap_pt = |rt: &mut rune::Runtime<CompactState>, point: (f32, f32)| {
        rt.pointer_down(point.0, point.1);
        rt.pointer_up(point.0, point.1);
        rt.frame(1.0 / 60.0);
    };
    for locale in ["en", "he"] {
        let mut rt = rune::Runtime::new(
            CompactState {
                locale,
                active: "alpha".into(),
                ..Default::default()
            },
            view_compact,
            (390.0, 844.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let a11y_closed = rt.accessibility_json();
        let trigger_node = crate::test_ui::find_node(&a11y_closed, PICKER_TRIGGER).unwrap();
        assert_eq!(trigger_node["role"], "combo-box");
        assert!(
            trigger_node["children"].is_null(),
            "{locale}: trigger text must stay a11y_hidden to avoid duplication: {trigger_node}"
        );
        let expected_status = catalogue::message(locale, "instanceTab.status.working").unwrap();
        assert!(
            trigger_node["description"]
                .as_str()
                .is_some_and(|d| d.contains(expected_status)),
            "{locale}: missing status description in {trigger_node}"
        );

        let pt = rt.find(PICKER_TRIGGER).unwrap();
        tap_pt(&mut rt, pt);
        assert!(rt.state.open);
        assert!(rt.find(PICKER_POPOVER).is_some());
        let expected_temp_help = catalogue::message(locale, "instanceTab.temporary.title").unwrap();
        let beta_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("t-beta"))
            .unwrap();
        assert_eq!(beta_el.help.as_deref(), Some(expected_temp_help));

        let beta_pt = rt.find("t-beta").unwrap();
        tap_pt(&mut rt, beta_pt);
        assert_eq!(rt.state.active, "beta");
        assert!(!rt.state.open);
        let trigger_temp = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some(PICKER_TRIGGER))
            .unwrap();
        assert_eq!(trigger_temp.help.as_deref(), Some(expected_temp_help));

        let pt = rt.find(PICKER_TRIGGER).unwrap();
        tap_pt(&mut rt, pt);
        let rect = rt.state.strip_state.more_rect("alpha").get();
        assert!(
            rect[2] > 0.0 && rect[3] > 0.0,
            "expected persisted more_rect: {rect:?}"
        );
        let more_pt = rt.find("m-alpha").unwrap();
        tap_pt(&mut rt, more_pt);
        assert_eq!(rt.state.context.len(), 1);
        assert_eq!(rt.state.context[0].0, "alpha");
        assert!(rt.state.context[0].1.0 > 0.0 && rt.state.context[0].1.1 > 0.0);

        let close_pt = rt.find("c-beta").unwrap();
        tap_pt(&mut rt, close_pt);
        assert_eq!(rt.state.closed, ["beta"]);
        assert!(!rt.state.open);

        let pt = rt.find(PICKER_TRIGGER).unwrap();
        tap_pt(&mut rt, pt);
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.open);
        assert_eq!(rt.presented_focus_key(), Some(PICKER_TRIGGER));
    }
}
