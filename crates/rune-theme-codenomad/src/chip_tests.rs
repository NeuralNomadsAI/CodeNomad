use super::*;
use crate::interruption::{DockCollapsedPill, DockHeader, DockHeading, DockKind, dock_header};
use crate::missions::{StatusTone, status_badge as mission_status_badge};
use crate::shell::{
    icons,
    notices::{
        HistoryChrome, history,
        sidebar::{
            ClearAction, SessionBadgeKind, SessionRowSlots, session_row, session_status_pill,
        },
    },
};
use crate::status_panel::{AutomationBadgeTone, goal_collapsed_summary, status_badge_pill};
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime, col, el};
use std::borrow::Cow;

fn find_a11y<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_a11y(child, key))
}

fn find_a11y_by_name<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    if node.get("name").and_then(Value::as_str) == Some(name) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_a11y_by_name(child, name))
}

fn has_state(node: &Value, state: &str) -> bool {
    node.get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s == state))
}

#[test]
fn status_badge_exposes_polite_live_status_and_hides_decorative_children() {
    let mut rt = Runtime::new(
        "Syncing",
        |status, cx| {
            layout::render(cx, |_| {
                col()
                    .w_full()
                    .h_full()
                    .items_start()
                    .gap(4.0)
                    .child(status_badge(status).key("live-badge"))
                    .child(
                        Chip::new("Alert")
                            .key("icon-status")
                            .tone(ChipTone::Permission)
                            .leading_icon(&icons::SHIELD_ALERT, 12.0)
                            .uppercase()
                            .a11y_label("Needs permission")
                            .help("Approve action")
                            .live_status()
                            .build(),
                    )
                    .child(
                        Chip::new("3")
                            .key("hidden-count")
                            .tone(ChipTone::AccentSoft)
                            .hide_inner_text()
                            .build(),
                    )
            })
        },
        (320.0, 140.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let live = find_a11y(&tree, "live-badge").expect("live status badge");
    assert_eq!(live["role"], "status");
    assert_eq!(live["name"], "Syncing");
    assert!(has_state(live, "live-polite"));
    assert!(live["children"].is_null());

    let icon_status = find_a11y(&tree, "icon-status").expect("icon status badge");
    assert_eq!(icon_status["role"], "status");
    assert_eq!(icon_status["name"], "Needs permission");
    assert_eq!(icon_status["description"], "Approve action");
    assert!(has_state(icon_status, "live-polite"));
    assert!(icon_status["children"].is_null());

    assert!(find_a11y(&tree, "hidden-count").is_none());

    rt.update(|status, _| *status = "Ready");
    rt.frame(0.016);
    let updated_tree = rt.accessibility_json();
    let updated = find_a11y(&updated_tree, "live-badge").expect("updated status badge");
    assert_eq!(updated["name"], "Ready");
}

#[test]
fn truncated_metadata_chip_preserves_full_text_without_live_status() {
    const LONG_LABEL: &str = "very-long-metadata-identifier-that-must-truncate";
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col().w_full().h_full().items_start().child(
                    Chip::new(LONG_LABEL)
                        .key("meta-trunc")
                        .tone(ChipTone::Metadata)
                        .max_width(60.0)
                        .help(LONG_LABEL)
                        .build(),
                )
            })
        },
        (200.0, 80.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let meta = find_a11y(&tree, "meta-trunc").expect("metadata chip in a11y tree");
    assert_ne!(meta["role"], "status");
    assert!(!has_state(meta, "live-polite"));

    let els = rt.elements();
    let meta_el = els
        .iter()
        .find(|e| e.key.as_deref() == Some("meta-trunc"))
        .expect("metadata chip element");
    let prefix = format!("{}/", meta_el.path);
    let text_el = els
        .iter()
        .find(|e| e.path.starts_with(&prefix) && e.text.is_some())
        .expect("metadata chip text element");
    assert!(text_el.truncate);
    assert!(text_el.text_cut);
    assert_eq!(text_el.text.as_deref(), Some(LONG_LABEL));
}

#[test]
fn interactive_chip_button_activates_by_pointer_and_enter_and_respects_disabled() {
    #[derive(Default)]
    struct App {
        active_clicks: usize,
        disabled_clicks: usize,
    }

    let mut rt = Runtime::new(
        App::default(),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w_full()
                    .h_full()
                    .items_start()
                    .gap(6.0)
                    .child(
                        Chip::new("Playbook")
                            .key("btn-active")
                            .tone(ChipTone::AccentOutline)
                            .build_button("Open playbook", false, None, true, |s: &mut App, _| {
                                s.active_clicks += 1
                            }),
                    )
                    .child(
                        Chip::new("Locked")
                            .key("btn-disabled")
                            .tone(ChipTone::Control)
                            .build_button("Locked action", true, None, true, |s: &mut App, _| {
                                s.disabled_clicks += 1
                            }),
                    )
            })
        },
        (240.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let active = find_a11y(&tree, "btn-active").expect("active button chip");
    assert_eq!(active["role"], "button");
    assert_eq!(active["name"], "Open playbook");
    assert!(!has_state(active, "disabled"));

    let disabled = find_a11y(&tree, "btn-disabled").expect("disabled button chip");
    assert_eq!(disabled["role"], "button");
    assert_eq!(disabled["name"], "Locked action");
    assert!(has_state(disabled, "disabled"));

    let (x, y) = rt.find("btn-active").expect("active chip rect");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.state.active_clicks, 1);

    rt.update(|_, tx| tx.focus("btn-active", true));
    rt.frame(0.016);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state.active_clicks, 2);

    let (dx, dy) = rt.find("btn-disabled").expect("disabled chip rect");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.016);
    assert_eq!(rt.state.disabled_clicks, 0);
}

#[test]
fn clearable_status_pill_isolated_from_row_selection_while_non_clearable_selects_row() {
    #[derive(Default)]
    struct App {
        cleared: usize,
        selected_clearable_row: usize,
        selected_live_row: usize,
    }

    let mut rt = Runtime::new(
        App::default(),
        |_, cx| {
            layout::render(cx, |_| {
                let on_clear: ClearAction<App> = Rc::new(|s: &mut App, _| s.cleared += 1);
                let clear_pill = session_status_pill(
                    "pill-clearable",
                    SessionBadgeKind::Idle,
                    "Idle",
                    Some("Clear status"),
                    Some("Clear Idle"),
                    Some(on_clear),
                );
                let live_pill = session_status_pill::<App>(
                    "pill-live",
                    SessionBadgeKind::Working,
                    "Working",
                    None,
                    None,
                    None,
                );
                col()
                    .w_full()
                    .h_full()
                    .child(session_row(
                        "row-clearable",
                        "Session Alpha",
                        false,
                        false,
                        false,
                        false,
                        false,
                        false,
                        SessionRowSlots {
                            status_pill: Some((clear_pill, Cow::Borrowed("Idle"))),
                            status_clearable: true,
                            ..SessionRowSlots::default()
                        },
                        |s: &mut App, _| s.selected_clearable_row += 1,
                    ))
                    .child(session_row(
                        "row-live",
                        "Session Beta",
                        false,
                        false,
                        false,
                        true,
                        false,
                        false,
                        SessionRowSlots {
                            status_pill: Some((live_pill, Cow::Borrowed("Working"))),
                            status_clearable: false,
                            ..SessionRowSlots::default()
                        },
                        |s: &mut App, _| s.selected_live_row += 1,
                    ))
            })
        },
        (crate::shell::PANEL_MIN[0], 140.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let clear_node = find_a11y(&tree, "pill-clearable").expect("clearable pill a11y");
    assert_eq!(clear_node["role"], "button");
    assert_eq!(clear_node["name"], "Clear Idle");
    assert!(clear_node["children"].is_null());

    let live_node = find_a11y(&tree, "pill-live").expect("live pill a11y");
    assert_eq!(live_node["role"], "status");
    assert_eq!(live_node["name"], "Working");
    assert!(has_state(live_node, "live-polite"));
    assert!(live_node["children"].is_null());

    let (cx, cy) = rt.find("pill-clearable").expect("clearable pill hit");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.016);
    assert_eq!(rt.state.cleared, 1);
    assert_eq!(rt.state.selected_clearable_row, 0);

    rt.update(|_, tx| tx.focus("pill-clearable", true));
    rt.frame(0.016);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state.cleared, 2);
    assert_eq!(rt.state.selected_clearable_row, 0);

    let (lx, ly) = rt.find("pill-live").expect("live pill hit");
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    rt.frame(0.016);
    assert_eq!(rt.state.selected_live_row, 1);
}

#[test]
fn section_counter_respects_a11y_hidden_and_visible_text() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w_full()
                    .h_full()
                    .items_start()
                    .gap(4.0)
                    .child(section_counter(4, true).key("counter-hidden"))
                    .child(section_counter(7, false).key("counter-visible"))
            })
        },
        (200.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    assert!(find_a11y(&tree, "counter-hidden").is_none());
    assert!(find_a11y_by_name(&tree, "4").is_none());

    let visible = find_a11y_by_name(&tree, "7").expect("visible section counter text");
    assert_ne!(visible["role"], "status");
    assert!(!has_state(visible, "live-polite"));
}

#[test]
fn missions_status_badge_exposes_live_status_while_automations_badges_stay_non_live() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w_full()
                    .h_full()
                    .items_start()
                    .gap(4.0)
                    .child(mission_status_badge("Running", StatusTone::Running).key("mission-live"))
                    .child(status_badge_pill("Active", AutomationBadgeTone::Active))
                    .child(goal_collapsed_summary(
                        "Paused",
                        AutomationBadgeTone::Paused,
                        "2/5",
                    ))
            })
        },
        (280.0, 140.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let mission = find_a11y(&tree, "mission-live").expect("mission status badge");
    assert_eq!(mission["role"], "status");
    assert!(has_state(mission, "live-polite"));
    assert!(mission.to_string().contains("\"Running\""));

    let active = find_a11y_by_name(&tree, "Active").expect("automation badge text");
    assert_ne!(active["role"], "status");
    assert!(!has_state(active, "live-polite"));

    let paused = find_a11y_by_name(&tree, "Paused").expect("goal summary badge text");
    assert_ne!(paused["role"], "status");
    assert!(!has_state(paused, "live-polite"));
}

#[test]
fn interruption_collapsed_pill_activates_without_duplicate_child_text_or_header_toggle() {
    #[derive(Default)]
    struct App {
        opens: usize,
        toggles: usize,
    }

    let mut rt = Runtime::new(
        App::default(),
        |_, cx| {
            layout::render(cx, |_| {
                dock_header(DockHeader::<App> {
                    kind: DockKind::Permission,
                    heading: DockHeading::Own {
                        title: "Permission required",
                        session_title: None,
                    },
                    collapsed: true,
                    toggle_label: "Toggle",
                    toggle_tooltip: "Toggle",
                    on_toggle: Rc::new(|s: &mut App| s.toggles += 1),
                    collapsed_pill: Some(DockCollapsedPill {
                        label: "Permission",
                        on_open: Rc::new(|s: &mut App| s.opens += 1),
                    }),
                    navigation: None,
                    origin_actions: None,
                    external_preview: None,
                })
            })
        },
        (360.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let pill = find_a11y(&tree, "pending-collapsed-pill").expect("collapsed permission pill");
    assert_eq!(pill["role"], "button");
    assert_eq!(pill["name"], "Permission");
    assert!(has_state(pill, "collapsed"));
    assert!(pill["children"].is_null());

    let (x, y) = rt.find("pending-collapsed-pill").expect("pill rect");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.state.opens, 1);
    assert_eq!(rt.state.toggles, 0);

    rt.update(|_, tx| tx.focus("pending-collapsed-pill", true));
    rt.frame(0.016);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state.opens, 2);
    assert_eq!(rt.state.toggles, 0);
}

#[test]
fn notification_history_unread_badge_exposes_aria_label_and_hides_count_text() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                history::<()>(
                    HistoryChrome {
                        title: "Notifications",
                        unread_badge: Some(("3".to_owned(), "3 unread".to_owned())),
                        close_control: el().key("close").role("button").label("Close"),
                        actions_toolbar: None,
                        filter_toolbar: None,
                    },
                    std::iter::empty(),
                    (360.0, 240.0),
                    |_, _| {},
                )
            })
        },
        (360.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let badge = find_a11y(&tree, "notification-history-unread-badge")
        .expect("notification history unread badge");
    assert_eq!(badge["name"], "3 unread");
    assert!(badge["children"].is_null());
}
