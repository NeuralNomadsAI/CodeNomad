use super::actions::TOUCH_BAR_TARGET;
use super::strip::strip_inner;
use super::*;
use crate::{Length, catalogue, layout, tokens};
use rune::El;

use rune::Cx;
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
                blank: false,
                status: Some(Status::Working),
                closable: true,
                temporary: false,
            },
            ProjectTab {
                id: "b",
                title: "Beta",
                help: None,
                blank: false,
                status: Some(Status::Permission),
                closable: true,
                temporary: false,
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
    assert!(tabs.iter().any(|e| e["t"] == "Alpha" && e["se"] == true));
    let close = catalogue::message("fr", "instanceTab.actions.close.ariaLabel").unwrap();
    assert_eq!(
        items
            .iter()
            .filter(|e| e["k"] == "button" && e["t"] == close)
            .count(),
        2
    );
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
fn long_titles_keep_folder_text_and_close_inside_the_tab() {
    const TITLE: &str =
        "Alpha synthetic project with a deliberately long folder label exceeding both tab maxima";
    fn long_view(s: &App, cx: &mut Cx<App>) -> El {
        layout::render(cx, |_| {
            tab::<App>(
                s.locale,
                &ProjectTab {
                    id: "a",
                    title: TITLE,
                    help: Some("/tmp/alpha-synthetic"),
                    blank: false,
                    status: None,
                    closable: true,
                    temporary: false,
                },
                s.active == "a",
                true,
                |_, _, _| {},
                |_, _, _| {},
            )
        })
    }
    for locale in ["en", "he"] {
        for selected in [false, true] {
            let mut rt = rune::Runtime::new(
                App {
                    active: if selected { "a" } else { "b" }.into(),
                    closed: vec![],
                    new: 0,
                    locale,
                },
                long_view,
                (400.0, 80.0),
                rune::Env::new(false, 1.0),
            );
            rt.frame(0.0);
            let elements = rt.elements();
            let control = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("t-a"))
                .unwrap()
                .rect;
            let content: Vec<_> = elements
                .iter()
                .filter(|e| {
                    e.role == "icon" && e.rect[2] == tokens(false).metric("tabGlyph", "width").px()
                        || e.text.as_deref() == Some(TITLE)
                })
                .collect();
            assert_eq!(content.len(), 2, "real folder and title elements");
            for element in content {
                assert!(
                    element.rect[0] >= control[0]
                        && element.rect[0] + element.rect[2] <= control[0] + control[2],
                    "{locale} selected={selected}: {:?} escapes {control:?}",
                    element.rect
                );
            }
            let occurrence = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("occurrence-a"))
                .unwrap()
                .rect;
            let close = elements
                .iter()
                .find(|e| e.key.as_deref() == Some("c-a"))
                .unwrap()
                .rect;
            assert!(
                close[0] >= occurrence[0] && close[0] + close[2] <= occurrence[0] + occurrence[2]
            );
        }
    }
}
#[test]
fn strip_keeps_css_height_in_a_phone_column() {
    fn column(s: &App, cx: &mut Cx<App>) -> El {
        rune::col()
            .w_full()
            .h_full()
            .child(view(s, cx))
            .child(rune::el().key("conversation").w_full().grow(1.0))
    }
    let mut rt = rune::Runtime::new(
        App {
            active: "a".into(),
            closed: vec![],
            new: 0,
            locale: "en",
        },
        column,
        (390.0, 844.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let bounds = |key| {
        elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap()
            .rect
    };
    let height = 49.0;
    assert_eq!(bounds("project-tabs"), [0.0, 0.0, 390.0, height]);
    assert_eq!(bounds("conversation"), [0.0, height, 390.0, 844.0 - height]);
}
#[test]
fn touch_actions_reserve_their_own_space_and_dispatch_separately() {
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
            let bell =
                crate::shell::notices::bell("bell", None, false, true, false, |s: &mut App, _| {
                    s.closed.push("bell".into())
                });
            strip_view(s, true, actions.into_iter().chain([bell]))
        })
    }
    for locale in ["fr", "he"] {
        for width in [320.0, 390.0, 430.0] {
            let mut rt = rune::Runtime::new(
                App {
                    active: "a".into(),
                    closed: vec![],
                    new: 0,
                    locale,
                },
                phone,
                (width, 844.0),
                rune::Env::new(false, 1.0),
            );
            rt.frame(0.0);
            let keys = [
                "project-tabs-new",
                "settings",
                "chat",
                crate::shell::notices::ANCHOR,
            ];
            let elements = rt.elements();
            let mut bounds = keys.map(|key| {
                elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap()
                    .rect
            });
            bounds.sort_by(|a, b| a[0].total_cmp(&b[0]));
            for [x, _, w, h] in bounds {
                assert!(
                    w >= 44.0 && h >= 44.0 && x >= 0.0 && x + w <= width,
                    "{locale}: {bounds:?}"
                );
            }
            assert!(
                bounds
                    .windows(2)
                    .all(|pair| pair[0][0] + pair[0][2] <= pair[1][0])
            );
            for key in keys {
                let point = rt.find(key).unwrap();
                tap(&mut rt, point);
            }
            assert_eq!(rt.state.new, 1);
            assert_eq!(rt.state.closed, ["settings", "chat", "bell"]);
        }
    }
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
                        blank: false,
                        status: None,
                        closable: true,
                        temporary: true,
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
fn desktop_and_touch_bar_actions_render_uniform_square_icon_buttons() {
    fn render_bar<const TOUCH: bool>(s: &App, cx: &mut Cx<App>) -> El {
        catalogue::with_locale(s.locale, || {
            layout::render(cx, |_| {
                let settings_label = catalogue::message(s.locale, "settings.title").unwrap();
                let bell_label = catalogue::message(s.locale, "toastHistory.title").unwrap();
                let remote_label =
                    catalogue::message(s.locale, "instanceTabs.remote.ariaLabel").unwrap();
                let remote_help =
                    catalogue::message(s.locale, "instanceTabs.remote.title").unwrap();
                let settings = BarAction::Settings
                    .button(TOUCH, settings_label, |s: &mut App| {
                        s.closed.push("settings".into());
                    })
                    .key("open-preferences");
                let bell = crate::shell::notices::bell(
                    bell_label,
                    None,
                    s.closed.iter().any(|k| k == "bell"),
                    TOUCH,
                    false,
                    |s: &mut App, _| s.closed.push("bell".into()),
                );
                let remote = BarAction::Remote
                    .button_tx(TOUCH, remote_label, remote_help, false, |s: &mut App, _| {
                        s.closed.push("remote".into())
                    })
                    .key("open-remote-control");
                strip_view(s, TOUCH, [settings, bell, remote])
            })
        })
    }
    for dark in [false, true] {
        for touch in [false, true] {
            for locale in ["en", "fr", "he"] {
                let expected_side = if touch {
                    TOUCH_BAR_TARGET
                } else {
                    tokens(dark).length(Length::TouchCompact).px()
                };
                let view_fn: fn(&App, &mut Cx<App>) -> El = if touch {
                    render_bar::<true>
                } else {
                    render_bar::<false>
                };
                let mut rt = rune::Runtime::new(
                    App {
                        active: "a".into(),
                        closed: vec![],
                        new: 0,
                        locale,
                    },
                    view_fn,
                    (if touch { 390.0 } else { 900.0 }, 120.0),
                    rune::Env::new(dark, 1.0),
                );
                rt.frame(0.0);
                let elements = rt.elements();
                let find_el = |key: &str| {
                    elements
                        .iter()
                        .find(|e| e.key.as_deref() == Some(key))
                        .unwrap_or_else(|| panic!("missing {key}"))
                };
                let settings = find_el("open-preferences");
                let bell = find_el(crate::shell::notices::ANCHOR);
                let remote = find_el("open-remote-control");
                assert_eq!(settings.rect[2], expected_side);
                assert_eq!(settings.rect[3], expected_side);
                assert_eq!(bell.rect[2], expected_side);
                assert_eq!(bell.rect[3], expected_side);
                assert_eq!(remote.rect[2], expected_side);
                assert_eq!(remote.rect[3], expected_side);
                assert_eq!(
                    settings.label.as_deref(),
                    catalogue::message(locale, "settings.title")
                );
                assert_eq!(
                    settings.help.as_deref(),
                    catalogue::message(locale, "settings.open.title")
                );
                assert_eq!(
                    bell.label.as_deref(),
                    catalogue::message(locale, "toastHistory.title")
                );
                assert_eq!(
                    remote.label.as_deref(),
                    catalogue::message(locale, "instanceTabs.remote.ariaLabel")
                );
                assert_eq!(
                    remote.help.as_deref(),
                    catalogue::message(locale, "instanceTabs.remote.title")
                );
                // Desktop Settings renders an icon, never a visible text button label.
                assert!(
                    !elements.iter().any(|e| {
                        e.text.as_deref() == catalogue::message(locale, "settings.title")
                    }),
                    "Settings topbar button must be an icon button in {locale}"
                );
                let rtl = catalogue::direction(locale) == "rtl";
                if rtl {
                    assert!(settings.rect[0] > bell.rect[0] && bell.rect[0] > remote.rect[0]);
                } else {
                    assert!(settings.rect[0] < bell.rect[0] && bell.rect[0] < remote.rect[0]);
                }
                // Pointer click and Enter activation both work on all 3 icon buttons.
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
        }
    }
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
fn narrow_phone_tab_bar_keeps_baseline_unbroken_and_actions_cleanly_separated() {
    fn single_tab_phone(s: &App, cx: &mut Cx<App>) -> El {
        catalogue::with_locale(s.locale, || {
            layout::render(cx, |_| {
                let settings = BarAction::Settings
                    .button(
                        true,
                        catalogue::message(s.locale, "settings.title").unwrap(),
                        |_: &mut App| {},
                    )
                    .key("open-preferences");
                let bell = crate::shell::notices::bell(
                    catalogue::message(s.locale, "toastHistory.title").unwrap(),
                    None,
                    false,
                    true,
                    false,
                    |_: &mut App, _| {},
                );
                strip_inner::<App>(
                    true,
                    true,
                    s.locale,
                    &[ProjectTab {
                        id: "a",
                        title: "CodeNomad",
                        help: None,
                        blank: false,
                        status: Some(Status::Idle),
                        closable: true,
                        temporary: false,
                    }],
                    Some("a"),
                    catalogue::message(s.locale, "instanceTabs.new.title").unwrap(),
                    catalogue::message(s.locale, "instanceTab.actions.close.ariaLabel").unwrap(),
                    false,
                    None,
                    |_, _, _| {},
                    |_, _, _| {},
                    |_, _| {},
                    [settings, bell],
                )
            })
        })
    }

    for dark in [false, true] {
        for locale in ["fr", "he"] {
            for width in [360.0_f32, 390.0, 412.0, 900.0] {
                let mut rt = rune::Runtime::new(
                    App {
                        active: "a".into(),
                        closed: vec![],
                        new: 0,
                        locale,
                    },
                    single_tab_phone,
                    (width, 120.0),
                    rune::Env::new(dark, 1.0),
                );
                for _ in 0..3 {
                    rt.frame(1.0 / 60.0);
                }
                let elements = rt.elements();
                let rect = |key: &str| {
                    elements
                        .iter()
                        .find(|e| e.key.as_deref() == Some(key))
                        .unwrap_or_else(|| panic!("missing {key}"))
                        .rect
                };
                let bar = rect("project-tabs");
                let baseline = rect("project-tabs-baseline");
                let tab = rect("occurrence-a");
                let new_btn = rect("project-tabs-new");
                let divider = rect("project-tabs-actions-divider");
                let settings = rect("open-preferences");
                let bell = rect(crate::shell::notices::ANCHOR);
                if width == 900.0 {
                    assert_eq!(divider[3], settings[3]);
                    assert_eq!(new_btn[1] + new_btn[3], bar[3]);
                    continue;
                }

                // Baseline spans the entire bar width at the very bottom.
                assert_eq!(baseline, [0.0, bar[3] - 1.0, width, 1.0]);
                // Active tab merges with the bottom edge of the bar.
                assert_eq!(tab[1] + tab[3], bar[3]);
                // Touch controls (+, settings, bell) and divider stay strictly above the baseline
                // and vertically centered in the lane above it.
                for (name, r) in [
                    ("new", new_btn),
                    ("settings", settings),
                    ("bell", bell),
                    ("divider", divider),
                ] {
                    assert!(
                        r[1] >= bar[1] && r[1] + r[3] <= baseline[1],
                        "{locale} w={width} dark={dark}: {name}={r:?} must sit above baseline={baseline:?}"
                    );
                }
                assert_eq!(new_btn[1], settings[1]);
                assert_eq!(settings[1], bell[1]);
                assert!(
                    divider[3] < settings[3] && divider[1] > settings[1],
                    "divider {divider:?} must sit compactly centered relative to touch actions {settings:?}"
                );
                // Clean horizontal inset from both screen edges and positive gap between tab and +.
                let rtl = catalogue::direction(locale) == "rtl";
                if rtl {
                    assert!(tab[0] + tab[2] < width);
                    assert!(new_btn[0] + new_btn[2] < tab[0]);
                    assert!(bell[0] > 0.0);
                } else {
                    assert!(tab[0] > 0.0);
                    assert!(new_btn[0] > tab[0] + tab[2]);
                    assert!(bell[0] + bell[2] < width);
                }
            }
        }
    }
}
