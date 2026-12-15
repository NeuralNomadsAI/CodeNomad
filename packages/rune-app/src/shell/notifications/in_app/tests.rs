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
    assert_eq!(s.notifications.in_app.toasts.entries().len(), 1);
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
    assert_eq!(s.notifications.in_app.toasts.entries().len(), 1);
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
    assert_eq!(inbox.toasts.front().unwrap().options.body, "Screen");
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
    assert_eq!(inbox.toasts.entries().len(), BUBBLES);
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
        inbox.toasts.front().unwrap().timer,
        theme::ToastTimer::Running {
            due: later + LIFETIME.as_secs_f64()
        }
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
            .toasts
            .entries()
            .iter()
            .rev()
            .map(|entry| entry.options.body.as_str())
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
    assert_eq!(inbox.toasts.entries().len(), 1);
    assert_eq!(inbox.toasts.front().unwrap().options.body, "Other backend");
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
        assert!(
            runtime
                .state
                .notifications
                .in_app
                .toasts
                .entries()
                .is_empty()
        );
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
        assert_eq!(s.notifications.in_app.toasts.entries().len(), 1);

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

fn find_a11y<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if v["key"] == key {
        return Some(v);
    }
    v["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_a11y(child, key))
}

fn has_a11y_state(node: &serde_json::Value, state: &str) -> bool {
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
