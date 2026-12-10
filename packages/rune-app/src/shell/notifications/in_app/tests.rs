use super::*;

#[test]
fn an_error_on_the_current_connection_is_visible_without_confirmed_settings() {
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    crate::settings::notification_test_config(&s, None);
    s.notifications.record();
    s.notifications.focused = false;
    super::super::emit_outcome(
        &mut s,
        super::super::Category::Settings,
        None,
        "Write failed",
        true,
    );
    super::super::messages::poll(&mut s);
    assert_eq!(s.notifications.in_app.unread(), 1);
    assert_eq!(s.notifications.in_app.bubbles.len(), 1);
    assert!(s.notifications.recorded().is_empty());
}

#[test]
fn the_bell_opens_history_from_the_keyboard_without_sending_a_system_notice() {
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    crate::settings::notification_test_config(
        &s,
        serde_json::json!({"settings":{"notificationRouting":{
            "settings":{"screen":false,"history":false,"system":false}
        }}}),
    );
    s.notifications.record();
    super::super::emit_outcome(
        &mut s,
        super::super::Category::Settings,
        None,
        "Recorded failure",
        true,
    );
    super::super::messages::poll(&mut s);
    assert!(s.notifications.recorded().is_empty());
    assert_eq!(s.notifications.in_app.unread(), 1);
    assert_eq!(s.notifications.in_app.bubbles.len(), 1);
    let mut runtime =
        rune::Runtime::new(s, crate::view, (900.0, 650.0), rune::Env::new(false, 1.0));
    runtime.frame(0.0);
    let bell = runtime
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(theme::ANCHOR))
        .unwrap();
    assert_eq!(
        bell.label.as_deref(),
        Some(
            format!(
                "{} · {}",
                t("toastHistory.title"),
                t("toastHistory.unread").replace("{count}", "1")
            )
            .as_str()
        )
    );
    runtime.update(|_, tx| tx.focus(theme::ANCHOR, true));
    runtime.frame(0.02);
    let enter = rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    };
    runtime.key(enter.clone());
    runtime.key_up(enter);
    runtime.frame(0.04);
    assert!(runtime.state.notifications.in_app.opened);
    let tree = runtime.accessibility_json().to_string();
    assert!(
        tree.contains("notification-history") && tree.contains("Recorded failure"),
        "{tree}"
    );
    assert!(tree.contains("notification-history-close"), "{tree}");
    runtime.update(|_, tx| tx.focus("notification-read-0", true));
    runtime.frame(0.06);
    let enter = rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    };
    runtime.key(enter.clone());
    runtime.key_up(enter);
    runtime.frame(0.08);
    assert_eq!(runtime.state.notifications.in_app.unread(), 0);
    assert_eq!(runtime.state.notifications.in_app.history.len(), 1);
}

#[test]
fn confirmed_destinations_control_history_and_bubbles_per_window() {
    let mut s = crate::init();
    let other = crate::init();
    super::super::messages::publish(
        &mut s,
        "Project",
        "Screen",
        None,
        Route {
            screen: true,
            history: false,
            system: false,
        },
        false,
        BubbleOptions::Default,
    );
    super::super::messages::publish(
        &mut s,
        "Project",
        "History",
        None,
        Route {
            screen: false,
            history: true,
            system: false,
        },
        false,
        BubbleOptions::Default,
    );
    let inbox = &s.notifications.in_app;
    assert_eq!(inbox.unread(), 1);
    assert_eq!(inbox.bubbles[0].0.body, "Screen");
    assert_eq!(inbox.history[0].0.body, "History");
    assert_eq!(other.notifications.in_app.unread(), 0);
    for _ in 0..HISTORY {
        s.notifications.in_app.push(
            "Project",
            "Earlier",
            None,
            &Route {
                screen: true,
                history: true,
                system: false,
            },
            BubbleOptions::Default,
        );
    }
    let inbox = &mut s.notifications.in_app;
    assert_eq!(inbox.history.len(), HISTORY);
    assert_eq!(inbox.bubbles.len(), BUBBLES);
    inbox.read(inbox.history[0].0.id);
    assert_eq!(inbox.unread(), HISTORY - 1);
}
#[test]
fn opening_history_pauses_screen_only_bubbles() {
    let mut inbox = Inbox::default();
    let start = 10.0;
    inbox.pause_bubbles(start);
    inbox.push(
        "Private",
        "Only on screen",
        None,
        &Route {
            screen: true,
            history: false,
            system: false,
        },
        BubbleOptions::Default,
    );
    let later = start + 30.0;
    inbox.resume_bubbles(later);
    assert_eq!(
        inbox.bubbles[0].1,
        BubbleDeadline::At(later + LIFETIME.as_secs_f64())
    );
    assert_eq!(inbox.unread(), 0);
}

#[test]
fn screen_toasts_use_their_own_deadline_and_announce_once_in_order() {
    let mut inbox = Inbox::default();
    let start = 10.0;
    inbox.pause_bubbles(start);
    let route = Route {
        screen: true,
        history: true,
        system: false,
    };
    inbox.push("Info", "First", None, &route, BubbleOptions::Default);
    inbox.push("Info", "Second", None, &route, BubbleOptions::Toast(1_800));
    inbox.push(
        "Info",
        "History only",
        None,
        &Route {
            screen: false,
            ..route
        },
        BubbleOptions::Default,
    );
    assert_eq!(inbox.announcement(), None);
    inbox.resume_bubbles(start);
    assert_eq!(inbox.next_expiration(), Some(start + 1.8));
    assert_eq!(
        inbox.announcement().as_deref(),
        Some("Info\nFirst\nInfo\nSecond")
    );
    assert_eq!(inbox.announcement(), None);
    assert_eq!(inbox.unread(), 3);
}

#[test]
fn a_zero_toast_duration_uses_the_toaster_default() {
    let mut inbox = Inbox::default();
    let start = 10.0;
    inbox.pause_bubbles(start);
    inbox.push(
        "Info",
        "Zero duration",
        None,
        &Route {
            screen: true,
            history: false,
            system: false,
        },
        BubbleOptions::Toast(0),
    );
    inbox.resume_bubbles(start);
    assert_eq!(inbox.next_expiration(), Some(start + 8.0));
}

#[test]
fn a_compaction_replaces_only_the_bubble_for_the_same_backend_and_session() {
    let mut inbox = Inbox::default();
    let route = Route {
        screen: true,
        history: true,
        system: false,
    };
    let target = Target {
        tab: Some("a".into()),
        backend_url: "http://127.0.0.1:9/".into(),
        server: Some("alpha".into()),
        occurrence: 1,
        workspace: "project".into(),
        session: "ses_example".into(),
    };
    let other = Target {
        server: Some("beta".into()),
        ..target.clone()
    };
    let duplicate_tab = Target {
        tab: Some("b".into()),
        occurrence: 2,
        ..target.clone()
    };
    let mut push = |body, target| {
        inbox.push(
            "Project",
            body,
            Some(target),
            &route,
            BubbleOptions::Compaction,
        )
    };
    push("First", target.clone());
    push("Other backend", other);
    push("Replacement", duplicate_tab);
    assert_eq!(
        inbox
            .bubbles
            .iter()
            .map(|(r, _)| r.body.as_str())
            .collect::<Vec<_>>(),
        ["Replacement", "Other backend"]
    );
    inbox.push(
        "Project",
        "History only",
        Some(target),
        &Route {
            screen: false,
            ..route
        },
        BubbleOptions::Compaction,
    );
    assert_eq!(inbox.bubbles.len(), 1);
    assert_eq!(inbox.bubbles[0].0.body, "Other backend");
    assert_eq!(
        inbox
            .history
            .iter()
            .map(|(r, _)| r.body.as_str())
            .collect::<Vec<_>>(),
        ["History only", "Replacement", "Other backend", "First"]
    );
}

#[test]
fn a_focused_bubble_action_accepts_enter_and_space() {
    for key in [rune::Key::Enter, rune::Key::Text(" ".into())] {
        let mut s = crate::init();
        crate::settings::notification_fixture(&s);
        s.notifications.in_app.push(
            "Project",
            "Bubble",
            None,
            &Route {
                screen: true,
                history: true,
                system: false,
            },
            BubbleOptions::Default,
        );
        let mut runtime =
            rune::Runtime::new(s, crate::view, (900.0, 650.0), rune::Env::new(false, 1.0));
        runtime.frame(0.0);
        runtime.update(|_, tx| tx.focus("notification-dismiss-0", true));
        runtime.frame(0.02);
        let key = rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        };
        runtime.key(key.clone());
        runtime.key_up(key);
        runtime.frame(0.04);
        assert!(runtime.state.notifications.in_app.bubbles.is_empty());
        assert_eq!(runtime.state.notifications.in_app.unread(), 1);
    }
}

#[test]
fn the_first_in_app_copy_does_not_claim_a_system_notice_while_focused() {
    let mut s = crate::init();
    let host = &mut s.notifications;
    let first = Target {
        tab: Some("a".into()),
        backend_url: "http://127.0.0.1:9/".into(),
        server: None,
        occurrence: 1,
        workspace: "first".into(),
        session: "ses_example".into(),
    };
    let second = Target {
        tab: Some("b".into()),
        occurrence: 2,
        workspace: "second".into(),
        ..first.clone()
    };
    let route = || Route {
        screen: false,
        history: true,
        system: true,
    };
    let mut initial = route();
    host.focused = true;
    super::super::messages::claim_routes(
        host,
        &first,
        super::super::Category::Sessions,
        "event",
        &mut initial,
        false,
    );
    assert!(initial.history && !initial.system);
    let mut duplicate = route();
    host.focused = false;
    super::super::messages::claim_routes(
        host,
        &second,
        super::super::Category::Sessions,
        "event",
        &mut duplicate,
        false,
    );
    assert!(!duplicate.history && duplicate.system);
}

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
        rt.state.notifications.in_app.bubbles.is_empty(),
        "bubble must expire once logical clock passes LIFETIME"
    );
    rt.frame(1.0 / 60.0);
    assert!(
        rt.wake_deadline().is_none(),
        "expired bubble must leave no residual wake deadlines: {:?}",
        rt.wake_deadline()
    );
}

#[test]
fn date_grouping_and_hhmm_formatting_handle_month_year_and_leap_day_boundaries() {
    assert_eq!(time::previous_day(2024, 3, 1), (2024, 2, 29));
    assert_eq!(time::previous_day(2025, 3, 1), (2025, 2, 28));
    assert_eq!(time::previous_day(2026, 1, 1), (2025, 12, 31));
    assert_eq!(
        time::classify_civil((2026, 11, 29, 9, 5), (2026, 11, 29)),
        (theme::DateGroup::Today, "09:05".to_owned())
    );
    assert_eq!(
        time::classify_civil((2026, 11, 28, 18, 42), (2026, 11, 29)),
        (theme::DateGroup::Yesterday, "18:42".to_owned())
    );
    assert_eq!(
        time::classify_civil((2026, 11, 24, 23, 0), (2026, 11, 29)),
        (theme::DateGroup::Earlier, "23:00".to_owned())
    );
}

#[test]
fn category_variants_map_errors_and_info_like_solid() {
    use super::super::{Category, messages};
    assert_eq!(messages::variant_for(false), theme::Variant::Info);
    assert_eq!(messages::variant_for(true), theme::Variant::Error);

    // Verify deliver()'s claim_routes -> publish sequence emits NeedsInput and SessionDone as Info
    // matching Solid `session-events.ts` (`notifySessionAttention`).
    let mut s = crate::init();
    let target = Target {
        tab: Some("a".into()),
        backend_url: "http://127.0.0.1:9/".into(),
        server: None,
        occurrence: 1,
        workspace: "ws".into(),
        session: "ses_1".into(),
    };
    for (category, id, body) in [
        (Category::NeedsInput, "perm-1", "Approval requested"),
        (Category::SessionDone, "done-1", "Session finished"),
    ] {
        let mut route = Route {
            screen: false,
            history: true,
            system: false,
        };
        messages::claim_routes(
            &mut s.notifications,
            &target,
            category,
            id,
            &mut route,
            false,
        );
        messages::publish(
            &mut s,
            "Project",
            body,
            Some(target.clone()),
            route,
            false,
            BubbleOptions::Default,
        );
        assert_eq!(
            s.notifications.in_app.history[0].0.variant,
            theme::Variant::Info
        );
    }
}

fn click_key(rt: &mut rune::Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("expected clickable element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn seed_filled_inbox(s: &mut State) {
    // 2026-11-29 14:30:00 UTC (mid-day in most zones so +/- 24h / 72h land cleanly on Yesterday / Earlier).
    let now_ms = 1_795_962_600_000_i64;
    let hour = 3_600_000_i64;
    let day = 24 * hour;
    let inbox = &mut s.notifications.in_app;
    inbox.clock_override_ms = Some(now_ms);
    inbox.push_history_entry(
        "Build failed",
        "Clippy reported 1 error in workspace.",
        theme::Variant::Error,
        now_ms - 10 * 60_000,
        false,
        None,
    );
    inbox.push_history_entry(
        "Permission required",
        "Session requested approval to run cargo test.",
        theme::Variant::Warning,
        now_ms - 45 * 60_000,
        false,
        None,
    );
    inbox.push_history_entry(
        "Session finished",
        "Completed refactoring and verified tests.",
        theme::Variant::Success,
        now_ms - day,
        false,
        None,
    );
    inbox.push_history_entry(
        "Workspace indexed",
        "Repository metadata refreshed cleanly.",
        theme::Variant::Info,
        now_ms - day - 2 * hour,
        true,
        None,
    );
    inbox.push_history_entry(
        "Update ready",
        "CodeNomad 1.2.0 notes archived.",
        theme::Variant::Info,
        now_ms - 4 * day,
        true,
        None,
    );
}

#[test]
fn filled_history_renders_date_groups_badges_and_responsive_geometry_in_dark_and_light() {
    for dark in [true, false] {
        for (size, mobile) in [((1280.0, 800.0), false), ((411.0, 914.0), true)] {
            let mut s = crate::init();
            crate::settings::notification_fixture(&s);
            s.shell.touch_override = mobile;
            seed_filled_inbox(&mut s);

            fn english(s: &State, cx: &mut rune::Cx<State>) -> El {
                crate::strings::with_locale("en", || crate::view(s, cx))
            }
            let mut rt = rune::Runtime::new(s, english, size, rune::Env::new(dark, 1.0));
            rt.frame(0.0);
            rt.frame(0.02);

            let elements = rt.elements();
            let bell = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(theme::ANCHOR))
                .expect("bell trigger must exist");
            let badge = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("notification-bell-badge"))
                .expect("bell unread badge must exist");
            assert_eq!(badge.text.as_deref(), Some("3"));
            assert!(
                badge.rect[0] >= bell.rect[0]
                    && badge.rect[0] + badge.rect[2] <= bell.rect[0] + bell.rect[2] + 1.0,
                "bell badge must stay overlaid inside bell bounds: bell={:?} badge={:?}",
                bell.rect,
                badge.rect
            );

            click_key(&mut rt, theme::ANCHOR);
            assert!(rt.state.notifications.in_app.opened);

            let open_els = rt.elements();
            let find = |key: &str| {
                open_els
                    .iter()
                    .find(|el| el.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key} (dark={dark}, mobile={mobile})"))
            };
            let panel = find("notification-history");
            assert!(
                panel.rect[0] >= -0.5
                    && panel.rect[1] >= -0.5
                    && panel.rect[0] + panel.rect[2] <= size.0 + 0.5
                    && panel.rect[1] + panel.rect[3] <= size.1 + 0.5,
                "notification panel must stay within viewport (dark={dark}, mobile={mobile}): panel={:?} size={size:?}",
                panel.rect
            );
            if mobile {
                assert!(
                    (panel.rect[2] - size.0).abs() <= 1.0
                        && (panel.rect[1] + panel.rect[3] - size.1).abs() <= 1.0
                        && panel.rect[3] <= size.1 * 0.80 + 1.5,
                    "mobile history must render as full-width bottom sheet <= 80dvh: {:?}",
                    panel.rect
                );
            } else {
                assert!(panel.rect[2] <= 380.5);
            }

            let header_badge = find("notification-history-unread-badge");
            let expected_unread = crate::strings::with_locale("en", || {
                t("toastHistory.unread").replace("{count}", "3")
            });
            assert_eq!(
                header_badge.label.as_deref(),
                Some(expected_unread.as_str())
            );
            let today = find("notification-group-today");
            let yesterday = find("notification-group-yesterday");
            let earlier = find("notification-group-earlier");
            assert!(today.rect[1] < yesterday.rect[1] && yesterday.rect[1] < earlier.rect[1]);

            for id in 0..5 {
                let time_el = find(&format!("notification-time-{id}"));
                let text = time_el.text.as_deref().unwrap_or_default();
                assert!(
                    text.len() == 5 && text.as_bytes()[2] == b':',
                    "expected HH:MM timestamp for item {id}, got {text:?}"
                );
                let _ = find(&format!("notification-indicator-{id}"));
            }
            for id in 0..3 {
                let _ = find(&format!("notification-unread-dot-{id}"));
            }
            for id in 3..5 {
                assert!(
                    open_els
                        .iter()
                        .all(|el| el.key.as_deref()
                            != Some(&format!("notification-unread-dot-{id}")))
                );
            }
            let _ = find("notification-mark-all-read");
            let _ = find("notification-clear-all");
            let _ = find("notification-open-settings");
            let _ = find("notification-filter-bar");
            for suffix in ["all", "info", "success", "warning", "error"] {
                let _ = find(&format!("notification-filter-{suffix}"));
            }
        }
    }
}

#[test]
fn filtering_mark_read_delete_clear_escape_and_settings_action_work_end_to_end() {
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    seed_filled_inbox(&mut s);
    s.notifications.sync_badge();
    assert_eq!(s.notifications.badge.get(), 3);

    let mut rt = rune::Runtime::new(s, crate::view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    click_key(&mut rt, theme::ANCHOR);
    assert!(rt.state.notifications.in_app.opened);

    // Filter to Error only.
    click_key(&mut rt, "notification-filter-error");
    assert_eq!(rt.state.notifications.in_app.filter, theme::Filter::Error);
    assert!(rt.find("notification-0").is_some());
    assert!(rt.find("notification-1").is_none());
    assert!(rt.find("notification-group-yesterday").is_none());

    // Delete the sole Error item -> empty-filter state while other history items still exist.
    click_key(&mut rt, "notification-dismiss-0");
    assert!(rt.find("notification-history-empty-filter").is_some());
    assert!(rt.find("notification-filter-bar").is_some());

    // Switch back to All -> remaining 4 items appear.
    click_key(&mut rt, "notification-filter-all");
    assert!(rt.find("notification-history-empty-filter").is_none());
    assert_eq!(rt.state.notifications.in_app.history.len(), 4);
    assert_eq!(rt.state.notifications.in_app.unread(), 2);
    assert_eq!(rt.state.notifications.badge.get(), 2);

    // Mark single item read -> unread drops from 2 to 1.
    click_key(&mut rt, "notification-read-1");
    assert_eq!(rt.state.notifications.in_app.unread(), 1);
    assert_eq!(rt.state.notifications.badge.get(), 1);
    assert!(rt.find("notification-unread-dot-1").is_none());

    // Mark all read -> unread drops to 0 and unread badges disappear.
    click_key(&mut rt, "notification-mark-all-read");
    assert_eq!(rt.state.notifications.in_app.unread(), 0);
    assert_eq!(rt.state.notifications.badge.get(), 0);
    assert!(rt.find("notification-history-unread-badge").is_none());
    assert!(rt.find("notification-bell-badge").is_none());

    // Escape closes popover and returns focus to the bell.
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.notifications.in_app.opened);

    // Reopen, filter to Warning, then close & reopen -> filter resets to All.
    click_key(&mut rt, theme::ANCHOR);
    click_key(&mut rt, "notification-filter-warning");
    assert_eq!(rt.state.notifications.in_app.filter, theme::Filter::Warning);
    click_key(&mut rt, "notification-history-close");
    click_key(&mut rt, theme::ANCHOR);
    assert_eq!(rt.state.notifications.in_app.filter, theme::Filter::All);

    // Clear all -> empty state hides filter/clear/mark-all but keeps Settings button.
    click_key(&mut rt, "notification-clear-all");
    assert!(rt.state.notifications.in_app.history.is_empty());
    assert!(rt.find("notification-history-empty").is_some());
    assert!(rt.find("notification-filter-bar").is_none());
    assert!(rt.find("notification-mark-all-read").is_none());
    assert!(rt.find("notification-clear-all").is_none());
    assert!(rt.find("notification-open-settings").is_some());

    // Clicking Settings closes popover cleanly.
    click_key(&mut rt, "notification-open-settings");
    assert!(!rt.state.notifications.in_app.opened);
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    assert_eq!(
        crate::settings::preferences_requested(&rt.state),
        Some("notifications")
    );
}

#[test]
fn bell_badge_pins_to_inline_end_in_ltr_and_rtl() {
    fn english(s: &State, cx: &mut rune::Cx<State>) -> El {
        crate::strings::with_locale("en", || crate::view(s, cx))
    }
    fn hebrew(s: &State, cx: &mut rune::Cx<State>) -> El {
        crate::strings::with_locale("he", || crate::view(s, cx))
    }

    let cases: [(&str, bool, fn(&State, &mut rune::Cx<State>) -> El); 2] =
        [("en", false, english), ("he", true, hebrew)];
    for (locale, rtl, render) in cases {
        let mut s = crate::init();
        seed_filled_inbox(&mut s);

        let mut rt = rune::Runtime::new(s, render, (1280.0, 800.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);

        let bell = rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(theme::ANCHOR))
            .expect("bell")
            .rect;
        let badge = rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("notification-bell-badge"))
            .expect("badge")
            .rect;
        let bell_center = bell[0] + bell[2] / 2.0;
        let badge_center = badge[0] + badge[2] / 2.0;
        if rtl {
            assert!(
                badge_center < bell_center,
                "RTL ({locale}) bell badge must sit at top-left (inline-end), bell={bell:?}, badge={badge:?}"
            );
            assert!(
                (badge[0] - (bell[0] + 2.0)).abs() <= 2.0,
                "RTL ({locale}) bell badge must stay ~2px from bell left edge, bell={bell:?}, badge={badge:?}"
            );
        } else {
            assert!(
                badge_center > bell_center,
                "LTR ({locale}) bell badge must sit at top-right (inline-end), bell={bell:?}, badge={badge:?}"
            );
            assert!(
                ((bell[0] + bell[2]) - (badge[0] + badge[2]) - 2.0).abs() <= 2.0,
                "LTR ({locale}) bell badge must stay ~2px from bell right edge, bell={bell:?}, badge={badge:?}"
            );
        }
    }
}

#[test]
fn app_update_meta_creates_deduplicated_bell_notification_with_action() {
    crate::strings::with_locale("fr", || {
        let mut s = crate::init();
        s.screen = crate::screen::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        crate::settings::notification_fixture_for(
            &s,
            backend.clone(),
            serde_json::json!({
                "locale": "fr",
                "settings": {
                    "notificationRouting": {
                        "updates": { "screen": true, "history": true, "system": false }
                    }
                }
            }),
        );
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend);
            l.version_meta = Some(crate::launcher::VersionMeta {
                server_version: Some("1.2.0-dev-a".into()),
                ui_version: Some("1.2.0-dev-a".into()),
                ui_source: Some("bundled".into()),
                update: Some(crate::launcher::UpdateOffer {
                    version: "1.2.0-dev-b".into(),
                    url: "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-b"
                        .into(),
                }),
                ..Default::default()
            });
        }

        // First poll creates the Update Available notification with action & unread count 1.
        super::super::messages::poll(&mut s);
        assert_eq!(s.notifications.in_app.history.len(), 1);
        assert_eq!(s.notifications.in_app.unread(), 1);
        assert_eq!(s.notifications.in_app.bubbles.len(), 1);

        // Subsequent polls with the same version are deduplicated.
        super::super::messages::poll(&mut s);
        assert_eq!(s.notifications.in_app.history.len(), 1);
        assert_eq!(s.notifications.in_app.unread(), 1);

        // Render and verify bell badge "1", history popover title, body, action, toolbar & filters.
        let mut rt = rune::Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("fr", || crate::view(s, cx)),
            (1280.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let badge = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("notification-bell-badge"))
            .expect("SH33: bell badge must appear for available update");
        assert_eq!(badge.text.as_deref(), Some("1"));

        click_key(&mut rt, theme::ANCHOR);
        assert!(rt.state.notifications.in_app.opened);
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Mise à jour disponible"), "{a11y}");
        assert!(a11y.contains("1.2.0-dev-b"), "{a11y}");
        assert!(a11y.contains("Obtenir la mise à jour"), "{a11y}");
        assert!(rt.find("notification-action-0").is_some());
        assert!(rt.find("notification-mark-all-read").is_some());
        assert!(rt.find("notification-filter-bar").is_some());

        // A newer version creates a new notification.
        if let Some(meta) = rt
            .state
            .screen
            .launcher_mut()
            .and_then(|l| l.version_meta.as_mut())
        {
            meta.update = Some(crate::launcher::UpdateOffer {
                version: "1.2.0-dev-c".into(),
                url: "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.0-dev-c".into(),
            });
        }
        super::super::messages::poll(&mut rt.state);
        assert_eq!(rt.state.notifications.in_app.history.len(), 2);
        assert_eq!(rt.state.notifications.in_app.unread(), 2);
    });
}
