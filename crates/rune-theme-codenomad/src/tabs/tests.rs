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
