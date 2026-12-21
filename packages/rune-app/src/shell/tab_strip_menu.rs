use super::{Panels, direct, host_supports_remote_control, notifications};
use crate::{State, breakpoints, screen, settings, strings::t};
use rune::El;
use rune_theme_codenomad::{
    action_menu::{self, Item, SurfaceOptions},
    shell::icons::{BELL, CONVERSATION, REMOTE, SETTINGS},
    tabs::overflow_trigger,
};
use std::rc::Rc;

pub(crate) const TRIGGER: &str = "project-tabs-actions-menu";
const POPOVER: &str = "project-tabs-actions-popover";

const ITEM_PREFERENCES: &str = "tab-strip-menu-preferences";
const ITEM_NOTIFICATIONS: &str = "tab-strip-menu-notifications";
const ITEM_DIRECT: &str = "tab-strip-menu-direct";
const ITEM_REMOTE: &str = "tab-strip-menu-remote";

pub(crate) fn is_collapsed(s: &State) -> bool {
    breakpoints::tab_strip_actions_collapsed(s.shell.width())
}

pub(super) fn anchor_or(s: &State, default: &'static str) -> &'static str {
    if s.workspace.is_some() && is_collapsed(s) {
        TRIGGER
    } else {
        default
    }
}

pub(super) fn unread_label(count: impl std::fmt::Display, label_key: &'static str) -> String {
    t(label_key).replace("{count}", &count.to_string())
}

pub(super) fn unread_badge(count: usize, label_key: &'static str) -> Option<(String, String)> {
    (count > 0).then(|| {
        let badge = if count > 9 {
            "9+".into()
        } else {
            count.to_string()
        };
        (badge, unread_label(count, label_key))
    })
}

pub(super) fn exact_unread_badge(
    count: usize,
    label_key: &'static str,
) -> Option<(String, String)> {
    (count > 0).then(|| (count.to_string(), unread_label(count, label_key)))
}

fn labeled_with_unread(title_key: &'static str, count: usize, unread_key: &'static str) -> String {
    let title = t(title_key);
    if count > 0 {
        format!("{title} · {}", unread_label(count, unread_key))
    } else {
        title.to_owned()
    }
}

pub(crate) fn close(s: &mut State) {
    s.shell.tab_strip_menu_open = false;
}

fn last_item_key(s: &State) -> &'static str {
    if host_supports_remote_control(s) {
        ITEM_REMOTE
    } else {
        ITEM_DIRECT
    }
}

fn combined_unread_badge(s: &State) -> Option<(String, String)> {
    let notif = notifications::unread_count(s);
    let direct_count = direct::unread_count(s);
    let total = notif.saturating_add(direct_count);
    let key = if notif > 0 {
        "toastHistory.unread"
    } else {
        "direct.unread"
    };
    unread_badge(total, key)
}

pub(crate) fn trigger(s: &State, touch: bool, skip_tab: bool) -> El {
    notifications::sync_touch(s, touch);
    let open_now = s.shell.tab_strip_menu_open;
    let label = t("messageItem.actions.more");
    let unread = combined_unread_badge(s);
    let last = last_item_key(s);
    let scope = s.input_scope.clone();
    overflow_trigger(
        label,
        unread,
        open_now,
        touch,
        skip_tab,
        TRIGGER,
        POPOVER,
        Some(ITEM_PREFERENCES.to_owned()),
        Some(last.to_owned()),
        move |s: &mut State, toggle, tx| {
            if !s.current_scope(&scope) {
                return false;
            }
            if toggle && s.shell.tab_strip_menu_open {
                close(s);
                false
            } else {
                Panels::dismiss_outside(s, tx);
                s.shell.tab_strip_menu_open = true;
                true
            }
        },
    )
}

fn menu_item(
    key: &'static str,
    glyph: &'static action_menu::Glyph,
    label: String,
    active: bool,
    press: impl Fn(&mut State, &mut rune::Tx) + 'static,
) -> Item<State> {
    let mut item = Item::new(key, &label, press);
    item.icon = Some(Rc::new(move || {
        action_menu::item_icon_active(glyph, active)
    }));
    item.selected = active;
    item
}

pub(crate) fn overlay(s: &State, overlays: &mut Vec<El>) {
    if !s.shell.tab_strip_menu_open || s.workspace.is_none() || !is_collapsed(s) {
        return;
    }
    let scope = s.input_scope.clone();
    let mut items = Vec::with_capacity(4);

    items.push(menu_item(
        ITEM_PREFERENCES,
        &SETTINGS,
        t("settings.title").to_owned(),
        settings::is_preferences_open(s),
        screen::action_tx(&scope, |s, tx| {
            Panels::dismiss_outside(s, tx);
            settings::open_preferences(s);
        }),
    ));

    let bell_label = labeled_with_unread(
        "toastHistory.title",
        notifications::unread_count(s),
        "toastHistory.unread",
    );
    items.push(menu_item(
        ITEM_NOTIFICATIONS,
        &BELL,
        bell_label,
        notifications::history_open(s),
        screen::action_tx(&scope, |s, tx| {
            Panels::dismiss_outside(s, tx);
            notifications::open_history(s, tx);
        }),
    ));

    let direct_label =
        labeled_with_unread("direct.title", direct::unread_count(s), "direct.unread");
    items.push(menu_item(
        ITEM_DIRECT,
        &CONVERSATION,
        direct_label,
        direct::is_open(s),
        screen::action_tx(&scope, |s, tx| {
            Panels::dismiss_outside(s, tx);
            direct::open_inbox(s, tx);
        }),
    ));

    if host_supports_remote_control(s) {
        items.push(menu_item(
            ITEM_REMOTE,
            &REMOTE,
            t("instanceTabs.remote.ariaLabel").to_owned(),
            false,
            screen::action_tx(&scope, |s, tx| {
                Panels::dismiss_outside(s, tx);
                settings::open_remote(s);
            }),
        ));
    }

    overlays.push(action_menu::surface(
        POPOVER.into(),
        t("messageItem.actions.more"),
        TRIGGER,
        SurfaceOptions {
            bounds: Some("application-shell"),
            viewport_width: Some(s.shell.width()),
            min_width: Some(action_menu::HEADER_MIN_WIDTH),
            ..Default::default()
        },
        action_menu::controlled_rows(items, true),
        screen::action_tx(&scope, |s, _| close(s)),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gallery::shell::fixture;
    use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};

    fn english(s: &State, cx: &mut Cx<State>) -> El {
        crate::strings::with_locale("en", || crate::view(s, cx))
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..8 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt
            .find(key)
            .unwrap_or_else(|| panic!("missing `{key}` in element tree"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn press_key(rt: &mut Runtime<State>, key: Key) {
        let event = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(event.clone());
        settle(rt);
        rt.key_up(event);
    }

    fn focused_key(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key)
    }

    fn narrow_runtime(touch: bool, size: (f32, f32)) -> Runtime<State> {
        let mut state = crate::init();
        fixture(&mut state);
        state.shell.touch_override = touch;
        let project = state.screen.launcher().unwrap().project.clone().unwrap();
        state.workspace = Some(crate::workspace::Ui::new());
        crate::workspace::opened(&mut state, &project);
        let mut rt = Runtime::new(state, english, size, Env::new(false, 1.0));
        settle(&mut rt);
        rt
    }

    #[test]
    fn narrow_project_tab_strip_collapses_actions_into_overflow_menu() {
        for (touch, size) in [(false, (639.0, 800.0)), (true, (390.0, 844.0))] {
            let mut rt = narrow_runtime(touch, size);

            assert!(
                rt.find(TRIGGER).is_some(),
                "overflow trigger missing (touch={touch})"
            );
            assert!(rt.find("open-preferences").is_none());
            assert!(rt.find("notification-history-toggle").is_none());
            assert!(rt.find("open-remote-control").is_none());

            click(&mut rt, TRIGGER);
            assert!(rt.state.shell.tab_strip_menu_open);
            assert!(super::super::shortcuts::overlay_open(&rt.state));
            assert!(super::super::shortcuts::occludes_preview(&rt.state));
            assert!(rt.find(POPOVER).is_some());
            assert!(rt.find(ITEM_PREFERENCES).is_some());
            assert!(rt.find(ITEM_NOTIFICATIONS).is_some());
            assert!(rt.find(ITEM_REMOTE).is_some());

            click(&mut rt, ITEM_NOTIFICATIONS);
            assert!(!rt.state.shell.tab_strip_menu_open);
            assert!(notifications::history_open(&rt.state));
            click(&mut rt, "notification-history-close");
            assert!(!notifications::history_open(&rt.state));
            assert_eq!(
                focused_key(&rt).as_deref(),
                Some(TRIGGER),
                "closing notification history while collapsed must return focus to overflow trigger"
            );
        }
    }

    #[test]
    fn overflow_menu_keyboard_and_unread_badge_work_when_collapsed() {
        let mut rt = narrow_runtime(false, (600.0, 800.0));
        rt.update(|s, tx| {
            crate::settings::notification_fixture(s);
            crate::settings::notification_test_config(
                s,
                serde_json::json!({"settings":{"notificationRouting":{
                    "settings":{"screen":false,"history":true,"system":false}
                }}}),
            );
            s.notifications.record();
            notifications::emit_outcome(
                s,
                notifications::Category::Settings,
                None,
                "Unread tab strip notice",
                true,
            );
            notifications::poll(s, tx);
            tx.focus(TRIGGER, true);
        });
        settle(&mut rt);

        assert!(rt.find("notification-bell-badge").is_some());
        assert!(rt.a11y_json().contains("More actions · 1 unread"));
        assert_eq!(focused_key(&rt).as_deref(), Some(TRIGGER));

        press_key(&mut rt, Key::Down);
        assert!(rt.state.shell.tab_strip_menu_open);
        assert_eq!(focused_key(&rt).as_deref(), Some(ITEM_PREFERENCES));
        assert!(rt.a11y_json().contains("Notification History · 1 unread"));

        press_key(&mut rt, Key::Escape);
        assert!(!rt.state.shell.tab_strip_menu_open);
        assert_eq!(focused_key(&rt).as_deref(), Some(TRIGGER));

        press_key(&mut rt, Key::Up);
        assert!(rt.state.shell.tab_strip_menu_open);
        assert_eq!(focused_key(&rt).as_deref(), Some(ITEM_REMOTE));
    }

    #[test]
    fn widening_viewport_restores_inline_actions_and_closes_overflow_menu() {
        let mut rt = narrow_runtime(false, (639.0, 800.0));

        click(&mut rt, TRIGGER);
        assert!(rt.state.shell.tab_strip_menu_open);

        rt.set_viewport((640.0, 800.0), 1.0);
        settle(&mut rt);
        assert!(!rt.state.shell.tab_strip_menu_open);
        assert!(rt.find(TRIGGER).is_none());
        assert!(rt.find("open-preferences").is_some());
        assert!(rt.find("notification-history-toggle").is_some());
        assert!(rt.find("open-remote-control").is_some());
    }
}
