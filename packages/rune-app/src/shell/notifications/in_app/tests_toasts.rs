use super::{view::close, *};
use crate::{strings::t, test_ui::find_node as find_a11y};

#[test]
fn active_bubble_keeps_a_single_logical_wake_deadline_across_idle_frames() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    crate::settings::notification_fixture(&s);
    s.notifications.in_app.push(
        "Project",
        "Saved",
        None,
        &Route {
            screen: true,
            history: true,
            system: false,
        },
        BubbleOptions::Default,
    );
    let mut rt = rune::Runtime::new(s, crate::view, (900.0, 650.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    let first_wake = rt
        .wake_deadline()
        .expect("active bubble must schedule its expiration wake");
    for _ in 0..180 {
        rt.frame(1.0 / 60.0);
        let wake = rt
            .wake_deadline()
            .expect("bubble remains active before LIFETIME elapses");
        assert!(
            (wake - first_wake).abs() < 1e-6,
            "bubble wake deadline must stay pinned on the logical clock instead of drifting: first={first_wake}, now={wake}"
        );
    }
    // Advancing past LIFETIME on the logical clock must expire the bubble with zero residual wakes.
    let remaining = (first_wake - rt.clock).max(0.0) + 0.05;
    rt.frame(remaining);
    assert!(
        rt.state.notifications.in_app.toasts.entries().is_empty(),
        "bubble must expire once logical clock passes LIFETIME"
    );
    rt.frame(1.0 / 60.0);
    assert!(
        rt.wake_deadline().is_none(),
        "expired bubble must leave no residual wake deadlines: {:?}",
        rt.wake_deadline()
    );
}

fn has_a11y_state(node: &rune::rune_json::Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|arr| arr.iter().any(|item| item == state))
}

#[test]
fn toast_region_announces_error_as_alert_and_info_as_status() {
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    let route = Route {
        screen: true,
        history: false,
        system: false,
    };
    s.notifications.in_app.push_variant_with_action(
        "Project",
        "Saved",
        theme::Variant::Info,
        None,
        false,
        None,
        &route,
        BubbleOptions::Default,
    );
    s.notifications.in_app.push_variant_with_action(
        "Project",
        "Write failed",
        theme::Variant::Error,
        None,
        false,
        None,
        &route,
        BubbleOptions::Default,
    );
    let mut rt = rune::Runtime::new(s, crate::view, (900.0, 650.0), rune::Env::new(false, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);

    let tree = rt.accessibility_json();
    let region = find_a11y(&tree, "notification-bubbles").expect("toast region landmark");
    assert_eq!(region["role"], "region");
    assert_eq!(region["name"], t("settings.nav.notifications"));

    let info = find_a11y(&tree, "notification-0").expect("info toast");
    assert_eq!(info["role"], "status");
    assert_eq!(info["name"], "Project");
    assert_eq!(info["description"], "Saved");
    assert!(has_a11y_state(info, "live-polite"));
    assert!(!has_a11y_state(info, "live-assertive"));

    let error = find_a11y(&tree, "notification-1").expect("error toast");
    assert_eq!(error["role"], "alert");
    assert_eq!(error["name"], "Project");
    assert_eq!(error["description"], "Write failed");
    assert!(has_a11y_state(error, "live-assertive"));
    assert!(!has_a11y_state(error, "live-polite"));
}

#[test]
fn toast_pauses_auto_dismiss_while_hovered_or_focused_and_dismisses_on_escape() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    crate::settings::notification_fixture(&s);
    let route = Route {
        screen: true,
        history: true,
        system: false,
    };
    s.notifications.in_app.push(
        "Project",
        "Saved",
        None,
        &route,
        BubbleOptions::Toast(2_000),
    );
    let mut rt = rune::Runtime::new(s, crate::view, (900.0, 650.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.frame(0.02);

    // Hovering the toast pauses auto-dismiss past its original 2s lifetime.
    let rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("notification-0"))
        .expect("toast card")
        .rect;
    rt.pointer_move(rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
    rt.frame(0.02);
    assert!(rt.state.notifications.in_app.hovered);
    rt.frame(4.0);
    assert_eq!(rt.state.notifications.in_app.toasts.entries().len(), 1);

    // Moving focus inside then leaving with the pointer keeps the timer paused.
    rt.update(|_, tx| tx.focus("notification-dismiss-0", true));
    rt.frame(0.02);
    assert!(rt.state.notifications.in_app.focused_within);
    rt.pointer_move(20.0, 600.0);
    rt.frame(0.02);
    assert!(!rt.state.notifications.in_app.hovered);
    assert!(rt.state.notifications.in_app.focused_within);
    rt.frame(4.0);
    assert_eq!(rt.state.notifications.in_app.toasts.entries().len(), 1);

    // Pressing Escape while focused inside dismisses the toast and resets pause state.
    let escape = rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    };
    rt.key(escape.clone());
    rt.key_up(escape);
    rt.frame(0.02);
    assert!(rt.state.notifications.in_app.toasts.entries().is_empty());
    assert!(!rt.state.notifications.in_app.hovered);
    assert!(!rt.state.notifications.in_app.focused_within);

    // A subsequent toast pauses on hover, then resumes and expires once the pointer leaves.
    rt.update(|s, _| {
        s.notifications.in_app.push(
            "Project",
            "Second",
            None,
            &route,
            BubbleOptions::Toast(2_000),
        );
    });
    rt.frame(0.02);
    let rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("notification-1"))
        .expect("second toast card")
        .rect;
    rt.pointer_move(rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
    rt.frame(0.02);
    rt.frame(4.0);
    assert_eq!(rt.state.notifications.in_app.toasts.entries().len(), 1);

    rt.pointer_move(20.0, 600.0);
    rt.frame(0.02);
    let wake = rt
        .wake_deadline()
        .expect("leaving toast must resume auto-dismiss wake");
    let remaining = (wake - rt.clock).max(0.0) + 0.05;
    rt.frame(remaining);
    assert!(rt.state.notifications.in_app.toasts.entries().is_empty());
}

#[test]
fn escape_only_dismisses_the_focused_toast_and_ignores_outside_focus() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    crate::settings::notification_fixture(&s);
    let route = Route {
        screen: true,
        history: false,
        system: false,
    };
    s.notifications
        .in_app
        .push("Project", "Older", None, &route, BubbleOptions::Default);
    s.notifications
        .in_app
        .push("Project", "Newer", None, &route, BubbleOptions::Default);
    let mut rt = rune::Runtime::new(s, crate::view, (900.0, 650.0), rune::Env::new(false, 1.0));
    rt.frame(0.0);
    rt.frame(0.02);
    assert_eq!(rt.state.notifications.in_app.toasts.entries().len(), 2);

    let escape = rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    };

    // Focusing a control outside the toast region leaves both stacked toasts open on Escape.
    rt.update(|_, tx| tx.focus(theme::ANCHOR, true));
    rt.frame(0.02);
    rt.key(escape.clone());
    rt.key_up(escape.clone());
    rt.frame(0.02);
    assert_eq!(rt.state.notifications.in_app.toasts.entries().len(), 2);

    // Focusing inside the newest toast dismisses only the newest toast on Escape.
    rt.update(|_, tx| tx.focus("notification-dismiss-1", true));
    rt.frame(0.02);
    rt.key(escape.clone());
    rt.key_up(escape.clone());
    rt.frame(0.02);
    assert_eq!(rt.state.notifications.in_app.toasts.entries().len(), 1);
    assert_eq!(
        rt.state
            .notifications
            .in_app
            .toasts
            .front()
            .expect("older toast stays open")
            .options
            .body,
        "Older"
    );

    // Focusing inside the remaining older toast dismisses it on Escape.
    rt.update(|_, tx| tx.focus("notification-dismiss-0", true));
    rt.frame(0.02);
    rt.key(escape.clone());
    rt.key_up(escape);
    rt.frame(0.02);
    assert!(rt.state.notifications.in_app.toasts.entries().is_empty());
}

#[test]
fn keyed_toast_wake_cancels_on_early_dismiss_history_open_and_hover_leave() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    crate::settings::notification_fixture(&s);
    let route = Route {
        screen: true,
        history: true,
        system: false,
    };
    s.notifications.in_app.push(
        "Project",
        "Early dismiss",
        None,
        &route,
        BubbleOptions::Toast(2_000),
    );
    let mut rt = rune::Runtime::new(s, crate::view, (900.0, 650.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.frame(0.02);
    assert!(
        rt.wake_deadline().is_some(),
        "active toast must arm its keyed wake"
    );

    // Early dismissal cancels the armed keyed wake immediately.
    rt.update(|s, tx| s.notifications.in_app.dismiss_record(0, tx.clock(), tx));
    rt.frame(0.02);
    assert!(rt.state.notifications.in_app.toasts.entries().is_empty());
    assert_eq!(
        rt.wake_deadline(),
        None,
        "early dismissal must cancel the armed toast wake"
    );

    // Opening history (via bell press or open_history) cancels the armed keyed wake.
    rt.update(|s, _| {
        s.notifications.in_app.push(
            "Project",
            "Pause and hover",
            None,
            &route,
            BubbleOptions::Toast(2_000),
        );
    });
    rt.frame(0.02);
    let before_history = rt
        .wake_deadline()
        .expect("second toast must arm its keyed wake");
    rt.update(|_, tx| tx.focus(theme::ANCHOR, true));
    rt.frame(0.02);
    let enter = rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    };
    rt.key(enter.clone());
    rt.key_up(enter);
    rt.frame(0.02);
    assert!(rt.state.notifications.in_app.opened);
    assert_eq!(
        rt.wake_deadline(),
        None,
        "opening history via bell must cancel the armed toast wake"
    );
    rt.frame(0.5);
    assert_eq!(rt.wake_deadline(), None);
    rt.update(|s, tx| close(s, tx));
    rt.frame(0.02);
    let after_history = rt
        .wake_deadline()
        .expect("closing history must re-arm the toast wake");
    assert!(
        after_history > before_history + 0.4,
        "closing history must replace the old deadline: before={before_history}, after={after_history}"
    );

    rt.update(|s, tx| open_history(s, tx));
    rt.frame(0.02);
    assert!(rt.state.notifications.in_app.opened);
    assert_eq!(
        rt.wake_deadline(),
        None,
        "open_history must cancel the armed toast wake"
    );
    rt.update(|s, tx| close(s, tx));
    rt.frame(0.02);
    let before_hover = rt
        .wake_deadline()
        .expect("toast wake must be armed before short hover");

    // A short hover cancels the old wake and leaving replaces it with the shifted deadline.
    let rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("notification-1"))
        .expect("second toast card")
        .rect;
    rt.pointer_move(rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.25);
    rt.frame(0.02);
    assert!(rt.state.notifications.in_app.hovered);
    assert_eq!(
        rt.wake_deadline(),
        None,
        "hovering toast must cancel the armed wake"
    );
    rt.frame(0.5);
    assert_eq!(rt.wake_deadline(), None);

    rt.pointer_leave();
    rt.frame(0.02);
    assert!(!rt.state.notifications.in_app.hovered);
    let after_hover = rt
        .wake_deadline()
        .expect("leaving toast must arm the shifted wake");
    assert!(
        after_hover > before_hover + 0.4,
        "hover-then-leave must replace the earlier deadline: before={before_hover}, after={after_hover}"
    );
    let past_old = (before_hover - rt.clock).max(0.0) + 0.05;
    rt.frame(past_old);
    assert_eq!(rt.state.notifications.in_app.toasts.entries().len(), 1);
    let still_after_hover = rt
        .wake_deadline()
        .expect("toast must still be scheduled for the shifted deadline");
    assert!((still_after_hover - after_hover).abs() < 1e-6);

    let remaining = (after_hover - rt.clock).max(0.0) + 0.05;
    rt.frame(remaining);
    assert!(rt.state.notifications.in_app.toasts.entries().is_empty());
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.wake_deadline(), None);
}

#[test]
fn late_hover_and_focus_callbacks_do_not_latch_when_history_open_or_empty() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    crate::settings::notification_fixture(&s);
    let mut rt = rune::Runtime::new(s, crate::view, (900.0, 650.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);

    // Late hover/focus callbacks while no toast is active cannot latch paused state.
    rt.update(|s, tx| {
        s.notifications.in_app.set_hovered(true, tx.clock(), tx);
        s.notifications
            .in_app
            .set_focused_within(true, tx.clock(), tx);
    });
    assert!(!rt.state.notifications.in_app.hovered);
    assert!(!rt.state.notifications.in_app.focused_within);
    assert!(!rt.state.notifications.in_app.paused());

    // Late hover/focus callbacks while history is open cannot latch paused state after closing.
    let route = Route {
        screen: true,
        history: true,
        system: false,
    };
    rt.update(|s, tx| {
        s.notifications.in_app.push(
            "Project",
            "No latch",
            None,
            &route,
            BubbleOptions::Toast(2_000),
        );
        open_history(s, tx);
        s.notifications.in_app.set_hovered(true, tx.clock(), tx);
        s.notifications
            .in_app
            .set_focused_within(true, tx.clock(), tx);
    });
    assert!(!rt.state.notifications.in_app.hovered);
    assert!(!rt.state.notifications.in_app.focused_within);

    rt.update(|s, tx| close(s, tx));
    rt.frame(0.02);
    assert!(!rt.state.notifications.in_app.paused());
    let wake = rt
        .wake_deadline()
        .expect("closing history must resume unlatched toast");
    let remaining = (wake - rt.clock).max(0.0) + 0.05;
    rt.frame(remaining);
    assert!(rt.state.notifications.in_app.toasts.entries().is_empty());
}

#[test]
fn toast_close_button_is_clickable_above_open_command_palette() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    crate::settings::notification_fixture(&s);
    s.notifications.in_app.push(
        "Update",
        "opencode 2.7.0",
        None,
        &Route {
            screen: true,
            history: true,
            system: false,
        },
        BubbleOptions::Default,
    );
    let mut rt = rune::Runtime::new(s, crate::view, (900.0, 650.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.update(|s, tx| crate::shell::command_palette::open(s, tx));
    rt.frame(0.02);
    rt.frame(0.02);
    assert!(crate::shell::command_palette::is_open(&rt.state));

    let rect = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("notification-dismiss-0"))
        .expect("toast close button")
        .rect;
    let (x, y) = (rect[0] + rect[2] * 0.5, rect[1] + rect[3] * 0.5);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(0.02);

    assert!(rt.state.notifications.in_app.toasts.entries().is_empty());
    assert!(crate::shell::command_palette::is_open(&rt.state));
}
