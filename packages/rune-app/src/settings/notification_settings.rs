use super::{
    Preferences,
    notification_routing::{Category, Destination},
};
pub(super) use crate::platform::notification_permission::Permission;
use crate::strings::t;
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole, info_trigger,
    layout::{self, Layout},
    settings as chrome,
    toggle_sweep::{Sweep, Timing},
};
use std::{cell::RefCell, rc::Rc};

type Route = (Category, Destination);
pub(super) type RoutingSweep = Sweep<Route>;

#[cfg(not(any(target_arch = "wasm32", mobile)))]
mod native;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) use native::NativePermission;

#[cfg(target_arch = "wasm32")]
pub(super) fn web_permission() -> Permission {
    use web_sys::NotificationPermission;
    match crate::platform::notifications::permission() {
        Some(NotificationPermission::Granted) => Permission::Granted,
        Some(NotificationPermission::Denied) => Permission::Denied,
        Some(NotificationPermission::Default) => Permission::Ask,
        _ => Permission::Unsupported,
    }
}

pub(super) fn view<S: 'static>(
    shared: &Rc<RefCell<Preferences>>,
    permission: Permission,
    info_open: Option<Destination>,
    sweep: Option<&RoutingSweep>,
    toggle_info: fn(&mut S, Destination),
    request: fn(&mut S),
) -> El {
    let prefs = shared.borrow();
    let label = |destination: Destination| {
        t(&format!(
            "settings.notifications.routing.{}",
            destination.key()
        ))
    };
    let info_text = |destination: Destination| {
        t(&format!(
            "settings.notifications.routing.{}.info",
            destination.key()
        ))
    };
    let supported = matches!(
        permission,
        Permission::Ask | Permission::Denied | Permission::Granted
    );
    let heading = chrome::card_title;
    let owner = shared.clone();
    let set_routes = move |s: &mut S, routes: Vec<Route>, enabled| {
        let mut prefs = owner.borrow_mut();
        if !prefs.notification_ready() {
            return;
        }
        let mut ask = false;
        for (category, destination) in routes {
            if prefs.notification_route(category, destination) != enabled {
                prefs.set_notification_route(category, destination, enabled);
                ask |=
                    enabled && destination == Destination::System && permission == Permission::Ask;
            }
        }
        drop(prefs);
        if ask {
            request(s);
        }
    };
    let mut table = col()
        .role("table")
        .label(t("settings.notifications.routing.caption"))
        .full_width()
        .child(chrome::checkbox_table_header_with_info(
            t("settings.notifications.routing.category"),
            Destination::ALL.map(|destination| {
                let title = label(destination);
                (
                    title,
                    info_trigger::tip(
                        title,
                        info_text(destination),
                        info_open == Some(destination),
                        move |s| toggle_info(s, destination),
                    )
                    .key(format!("notifications-info-{}", destination.key())),
                )
            }),
        ));
    for category in Category::ALL {
        let category_label = t(&format!(
            "settings.notifications.category.{}",
            category.key()
        ));
        table = table.child(chrome::checkbox_table_row(
            category_label,
            Destination::ALL.map(|destination| {
                let system = destination == Destination::System;
                let route = (category, destination);
                let checked =
                    !(system && cfg!(mobile)) && prefs.notification_route(category, destination);
                let displayed = sweep
                    .and_then(|sweep| sweep.preview(&route))
                    .unwrap_or(checked);
                let disabled = !prefs.notification_ready() || system && !supported;
                let owner = shared.clone();
                let set_route = set_routes.clone();
                let toggle = move |s: &mut S| {
                    let checked = owner.borrow().notification_route(category, destination);
                    set_route(s, vec![route], !checked);
                };
                let button = rune_theme_codenomad::selection_controls::Checkbox::cell(
                    format!("{category_label} · {}", label(destination)),
                    displayed,
                )
                .disabled(disabled)
                .on_toggle(toggle.clone())
                .build()
                .key(format!("{}-{}", category.key(), destination.key()));
                if let Some(sweep) = sweep.filter(|_| !disabled) {
                    let set_routes = set_routes.clone();
                    sweep.control(
                        button,
                        "notification-routing",
                        route,
                        checked,
                        Timing::OnRelease,
                        move |s, _| toggle(s),
                        move |s, routes, on, _| set_routes(s, routes, on),
                    )
                } else {
                    button
                }
            }),
        ));
    }

    let title = t("settings.notifications.allowVisible.title");
    let focused = prefs.notifications_focused();
    let owner = shared.clone();
    let retry = shared.clone();
    let icon_title = t("settings.notifications.icon.sessionStatus");
    let icon_owner = shared.clone();
    let icon_row = chrome::setting_row(
        icon_title,
        rune_theme_codenomad::selection_controls::Checkbox::cell(
            icon_title,
            prefs.icon_session_status(),
        )
        .disabled(!prefs.notification_ready())
        .on_toggle(move |_: &mut S| {
            let mut prefs = icon_owner.borrow_mut();
            let enabled = !prefs.icon_session_status();
            prefs.set_icon_session_status(enabled);
        })
        .build()
        .key("notifications-icon-status"),
    );
    col()
        .full_width()
        .children(prefs.notifications_error().map(|error| {
            layout::action_row()
                .child(rune_theme_codenomad::feedback::inline_error(t(error)))
                .child(chrome::secondary_action(
                    t("sessionList.loadError.retry"),
                    !prefs.can_retry(),
                    move |_: &mut S| {
                        retry.borrow_mut().retry_notifications();
                    },
                ))
        }))
        .child(chrome::card(table))
        // Mobile apps publish no icon badge.
        .children((!cfg!(mobile)).then(|| {
            chrome::card(
                col()
                    .full_width()
                    .separate(Space::Sm)
                    .child(heading(t("settings.notifications.icon.title")))
                    .child(icon_row),
            )
        }))
        .child(chrome::card(
            col()
                .full_width()
                .separate(Space::Sm)
                .child(heading(t("settings.notifications.system.title")))
                .children((permission == Permission::Ask).then(|| {
                    layout::action_row().child(chrome::secondary_action(
                        t("settings.notifications.requestPermission.action"),
                        false,
                        request,
                    ))
                }))
                .child(chrome::setting_row(
                    title,
                    rune_theme_codenomad::selection_controls::Checkbox::cell(
                        title,
                        focused && !cfg!(mobile),
                    )
                    .disabled(!supported || !prefs.notification_ready())
                    .on_toggle(move |_: &mut S| {
                        let mut prefs = owner.borrow_mut();
                        let enabled = !prefs.notifications_focused();
                        prefs.set_notifications_focused(enabled);
                    })
                    .build()
                    .key("notifications-allow-focused"),
                ))
                .children(match permission {
                    Permission::Unsupported => Some(
                        text(t(if cfg!(target_os = "android") {
                            "settings.notifications.android.unavailable"
                        } else {
                            "settings.notifications.unsupportedNote"
                        }))
                        .text_role(TextRole::Small)
                        .role("status")
                        .wrap(),
                    ),
                    Permission::Denied => Some(rune_theme_codenomad::feedback::inline_error(t(
                        "settings.notifications.messages.permissionRequestDenied",
                    ))),
                    _ => None,
                }),
        ))
}

#[cfg(test)]
#[test]
fn a_system_check_requests_permission_in_its_click_but_a_history_check_does_not() {
    struct State {
        prefs: Rc<RefCell<Preferences>>,
        prompts: usize,
        permission: Permission,
    }
    let shared = Rc::new(RefCell::new(Preferences::default()));
    {
        let mut prefs = shared.borrow_mut();
        prefs.fixture();
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    for (permission, blocked) in [
        (Permission::Unsupported, true),
        (Permission::Ask, false),
        (Permission::Denied, false),
        (Permission::Granted, false),
    ] {
        let state = State {
            prefs: shared.clone(),
            prompts: 0,
            permission,
        };
        let mut runtime = rune::Runtime::new(
            state,
            |s, _| {
                view(
                    &s.prefs,
                    s.permission,
                    None,
                    None,
                    |_: &mut State, _| {},
                    |s: &mut State| s.prompts += 1,
                )
            },
            (720.0, 700.0),
            rune::Env::new(false, 1.0),
        );
        runtime.frame(0.0);
        let tree = runtime.accessibility_json().to_string();
        // Mobile hides the app icon option.
        assert_eq!(
            tree.matches("\"role\":\"check-box\"").count(),
            if cfg!(mobile) { 28 } else { 29 }
        );
        assert_eq!(tree.matches("\"role\":\"column-header\"").count(), 4);
        assert_eq!(tree.matches("\"role\":\"row-header\"").count(), 9);
        assert_eq!(tree.matches("\"role\":\"cell\"").count(), 27);
        assert_eq!(tree.contains("\"disabled\""), blocked);
        if permission != Permission::Ask {
            continue;
        }
        runtime.update(|_, tx| tx.focus("needsInput-screen", true));
        runtime.frame(0.02);
        for expected in [
            "needsInput-history",
            "needsInput-system",
            "sessionDone-screen",
        ] {
            let event = rune::KeyEvent {
                key: rune::Key::Tab,
                mods: rune::Mods::default(),
            };
            runtime.key(event.clone());
            runtime.key_up(event);
            runtime.frame(0.02);
            runtime.update(|_, tx| assert_eq!(tx.focused(), Some(expected)));
        }
        let click = |runtime: &mut rune::Runtime<State>, key| {
            let (x, y) = runtime.find(key).unwrap();
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
            runtime.frame(0.02);
        };
        click(&mut runtime, "copy-history");
        assert_eq!(runtime.state.prompts, 0);
        click(&mut runtime, "copy-system");
        assert_eq!(runtime.state.prompts, 1);
    }
}

#[cfg(test)]
#[test]
fn routing_sweep_stages_changes_and_requests_system_permission_once_on_release() {
    struct State {
        prefs: Rc<RefCell<Preferences>>,
        sweep: RoutingSweep,
        prompts: usize,
    }
    let shared = Rc::new(RefCell::new(Preferences::default()));
    {
        let mut prefs = shared.borrow_mut();
        prefs.fixture();
        prefs.backend =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    }
    let mut rt = rune::Runtime::new(
        State {
            prefs: shared,
            sweep: RoutingSweep::default(),
            prompts: 0,
        },
        |s, _| {
            view(
                &s.prefs,
                Permission::Ask,
                None,
                Some(&s.sweep),
                |_: &mut State, _| {},
                |s: &mut State| s.prompts += 1,
            )
        },
        (720.0, 700.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("files-system").unwrap();
    let (end_x, end_y) = rt.find("sessions-system").unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.02);
    rt.pointer_move(end_x, end_y);
    rt.frame(0.02);
    for category in [Category::Files, Category::Projects, Category::Sessions] {
        assert_eq!(
            rt.state.sweep.preview(&(category, Destination::System)),
            Some(true)
        );
        assert!(
            !rt.state
                .prefs
                .borrow()
                .notification_route(category, Destination::System)
        );
    }
    assert_eq!(rt.state.prompts, 0);
    rt.pointer_up(end_x, end_y);
    rt.frame(0.02);
    for category in [Category::Files, Category::Projects, Category::Sessions] {
        assert!(
            rt.state
                .prefs
                .borrow()
                .notification_route(category, Destination::System)
        );
    }
    assert_eq!(rt.state.prompts, 1);
}

#[cfg(test)]
#[test]
fn notification_settings_renders_status_and_denied_alert_in_both_themes() {
    struct Harness {
        dark: bool,
        prefs: Rc<RefCell<Preferences>>,
        permission: Permission,
    }
    for dark in [false, true] {
        let shared = Rc::new(RefCell::new(Preferences::default()));
        {
            let mut prefs = shared.borrow_mut();
            prefs.fixture();
            prefs.fixture_locale("en");
        }
        for (permission, expected_role) in [
            (Permission::Unsupported, "\"role\":\"status\""),
            (Permission::Denied, "\"role\":\"alert\""),
        ] {
            let mut rt = rune::Runtime::new(
                Harness {
                    dark,
                    prefs: shared.clone(),
                    permission,
                },
                |s, cx| {
                    rune_theme_codenomad::settings::render(cx, s.dark, None, |_| {
                        crate::strings::with_locale("en", || {
                            view(
                                &s.prefs,
                                s.permission,
                                None,
                                None,
                                |_: &mut Harness, _| {},
                                |_: &mut Harness| {},
                            )
                        })
                    })
                },
                (720.0, 700.0),
                rune::Env::new(dark, 1.0),
            );
            rt.frame(0.02);
            let tree = rt.accessibility_json().to_string();
            assert!(
                tree.contains(expected_role),
                "dark={dark}: missing {expected_role} in notification settings"
            );
        }
    }
}
