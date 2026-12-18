use super::*;
use crate::{Phase, files::test_http::Http};
use rune::{Key, KeyEvent, Mods};

#[test]
fn queued_actions_have_hover_and_keyboard_help() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![queued("q1", Delivery::Queue, "Follow-up")],
        );
        let mut rt = runtime(s);
        let key = "queued-edit-q1";
        let button = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap();
        let label = "Edit queued prompt";
        assert_eq!(button.role, "button");
        assert_eq!(button.label.as_deref(), Some(label));

        let (x, y) = rt.find(key).unwrap();
        rt.pointer_move(x, y);
        rt.frame(1.0);
        rt.frame(1.0);
        assert_eq!(rt.help_tooltip().map(|(text, _)| text), Some(label));

        rt.pointer_leave();
        rt.update(|_, tx| tx.focus(key, true));
        rt.frame(0.02);
        assert_eq!(rt.help_tooltip().map(|(text, _)| text), Some(label));
    });
}

#[test]
fn narrow_queued_actions_dispatch_by_keyboard_and_disable_while_busy() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![queued("q1", Delivery::Queue, "Follow-up")],
        );
        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
            (320.0, 914.0),
            Env::new(false, 1.0),
        );
        settle(&mut rt);
        let press = |rt: &mut Runtime<State>, key| {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            settle(rt);
        };
        rt.update(|_, tx| tx.focus("queued-actions-q1:trigger", true));
        settle(&mut rt);
        press(&mut rt, Key::Enter);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.role == "menuitem" && e.label.as_deref() == Some("Copy"))
        );
        assert!(
            rt.elements().iter().any(|e| {
                e.role == "menuitem" && e.label.as_deref() == Some("Edit queued prompt")
            })
        );
        rt.set_viewport((1000.0, 914.0), 1.0);
        settle(&mut rt);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.role == "menuitem" && e.focused)
        );
        press(&mut rt, Key::Escape);
        assert!(
            rt.elements()
                .iter()
                .any(|e| { e.key.as_deref() == Some("queued-copy-q1") && e.focused })
        );
        rt.set_viewport((320.0, 914.0), 1.0);
        settle(&mut rt);
        assert!(
            rt.elements()
                .iter()
                .any(|e| { e.key.as_deref() == Some("queued-actions-q1:trigger") && e.focused })
        );
        press(&mut rt, Key::Enter);
        press(&mut rt, Key::Down);
        press(&mut rt, Key::Enter);
        rt.update_if(crate::chat::message_actions::poll);
        assert!(rt.state.transcript_display.queue.pending());
        let request = http.accept().await;
        assert_eq!(request.body, json!({"delivery": "steer"}));

        click(&mut rt, "queued-actions-q1:trigger");
        assert!(rt.elements().iter().any(|e| {
            e.role == "menuitem" && e.label.as_deref() == Some("Remove queued prompt")
        }));
        click(&mut rt, "queued-actions-q1:item:remove");
        rt.update_if(crate::chat::message_actions::poll);
        http.quiet().await;
        request.reply(200, json!({"ok": true})).await;
        wait_queue(&mut rt, "delivery settled", |s| {
            !s.transcript_display.queue.pending()
        })
        .await;
        assert_eq!(
            rt.state.transcript_display.queue.items()[0].delivery,
            Delivery::Steer
        );
    });
}

#[test]
fn queued_copy_works_inline_and_in_overflow_with_transient_feedback_without_mutating() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![
                queued("q1", Delivery::Queue, "Copy this follow-up"),
                queued("q2", Delivery::Steer, "   "),
            ],
        );
        let mut rt = runtime(s);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);

        // Inline actions mount for non-empty queued prompts.
        assert!(rt.find("queued-copy-q1").is_some());
        assert!(rt.find("queued-delivery-q1").is_some());
        assert!(rt.find("queued-edit-q1").is_some());
        assert!(rt.find("queued-remove-q1").is_some());

        // Whitespace-only queued prompt omits Copy while keeping queue controls.
        assert!(rt.find("queued-copy-q2").is_none());
        assert!(rt.find("queued-delivery-q2").is_some());

        let button_label = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .and_then(|e| e.label)
        };
        assert_eq!(button_label(&rt, "queued-copy-q1").as_deref(), Some("Copy"));

        // Clicking inline Copy copies the queued text without mutating or removing the row.
        click(&mut rt, "queued-copy-q1");
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some("Copy this follow-up")
        );
        assert_eq!(
            button_label(&rt, "queued-copy-q1").as_deref(),
            Some("Copied!")
        );
        assert_eq!(rt.state.transcript_display.queue.items().len(), 2);
        assert_eq!(
            rt.state.transcript_display.queue.items()[0].text,
            "Copy this follow-up"
        );
        assert!(!rt.state.transcript_display.queue.pending());
        http.quiet().await;

        // Transient "Copied!" label reverts to "Copy" after the 2s feedback window.
        rt.frame(COPY_FEEDBACK_SECONDS + 0.1);
        rt.update_if(poll);
        rt.frame(0.02);
        assert_eq!(button_label(&rt, "queued-copy-q1").as_deref(), Some("Copy"));

        // Narrow overflow menu exposes Copy first and keeps it usable even while queue is stale.
        rt.set_viewport((320.0, 914.0), 1.0);
        settle(&mut rt);
        assert!(rt.find("queued-copy-q1").is_none());
        rt.update(|s, _| s.transcript_display.queue.failed());
        settle(&mut rt);

        click(&mut rt, "queued-actions-q1:trigger");
        let menu_labels: Vec<String> = rt
            .elements()
            .into_iter()
            .filter(|e| {
                e.role == "menuitem"
                    && e.key
                        .as_deref()
                        .is_some_and(|key| key.starts_with("queued-actions-q1:item:"))
            })
            .filter_map(|e| e.label)
            .collect();
        assert_eq!(
            menu_labels,
            vec![
                "Copy",
                "Steer now",
                "Edit queued prompt",
                "Remove queued prompt",
            ]
        );

        let fresh_clipboard = rune::clipboard::memory();
        rt.use_clipboard(&fresh_clipboard);
        let copy_key = "queued-actions-q1:item:copy";
        click(&mut rt, copy_key);
        rt.update_if(crate::chat::message_actions::poll);
        assert_eq!(
            fresh_clipboard.text().as_deref().map(String::as_str),
            Some("Copy this follow-up")
        );
        assert_eq!(rt.state.transcript_display.queue.items().len(), 2);
        http.quiet().await;

        // Re-opening the overflow menu within 2s shows "Copied!", then reverts after timeout.
        click(&mut rt, "queued-actions-q1:trigger");
        assert_eq!(button_label(&rt, copy_key).as_deref(), Some("Copied!"));
        rt.frame(COPY_FEEDBACK_SECONDS + 0.1);
        rt.update_if(poll);
        rt.frame(0.02);
        assert_eq!(button_label(&rt, copy_key).as_deref(), Some("Copy"));
    });
}

#[test]
fn queued_actions_focus_ownership_and_keyboard_navigation_across_all_four_actions() {
    assert_eq!(focused_action_owner("queued-copy-q1"), Some("q1"));
    assert_eq!(focused_action_owner("queued-delivery-q1"), Some("q1"));
    assert_eq!(focused_action_owner("queued-edit-q1"), Some("q1"));
    assert_eq!(focused_action_owner("queued-remove-q1"), Some("q1"));
    assert_eq!(
        focused_action_owner("queued-actions-q1:trigger"),
        Some("q1")
    );
    assert_eq!(focused_action_owner("copy-message-q1"), None);

    platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.transcript_display.queue.fixture_set(
            Some(http.backend.clone()),
            vec![queued("q1", Delivery::Queue, "Keyboard follow-up")],
        );
        let mut rt = runtime(s);
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);

        let press = |rt: &mut Runtime<State>, key| {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            rt.update(|s, tx| {
                let _ = crate::transcript_state::Display::poll(s, false, tx.clock(), tx);
            });
            settle(rt);
        };
        let focused_key = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| e.focused)
                .and_then(|e| e.key)
        };

        // Focusing queued-copy-q1 and pressing Enter copies text without hover.
        rt.update(|_, tx| tx.focus("queued-copy-q1", true));
        rt.update(|s, tx| {
            let _ = crate::transcript_state::Display::poll(s, false, tx.clock(), tx);
        });
        settle(&mut rt);

        press(&mut rt, Key::Enter);
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some("Keyboard follow-up")
        );
        assert_eq!(rt.state.transcript_display.queue.items().len(), 1);
        http.quiet().await;

        // Tab walks cleanly across all four inline queued actions.
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-copy-q1"));
        press(&mut rt, Key::Tab);
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-delivery-q1"));
        press(&mut rt, Key::Tab);
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-edit-q1"));
        press(&mut rt, Key::Tab);
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-remove-q1"));

        // Resizing narrow from queued-copy-q1 preserves focus on the overflow trigger.
        rt.update(|_, tx| tx.focus("queued-copy-q1", true));
        settle(&mut rt);
        rt.set_viewport((320.0, 914.0), 1.0);
        settle(&mut rt);
        assert_eq!(
            focused_key(&rt).as_deref(),
            Some("queued-actions-q1:trigger")
        );

        // Opening the overflow menu navigates all four actions by ArrowDown.
        press(&mut rt, Key::Enter);
        let focused_menu_label = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| e.role == "menuitem" && e.focused)
                .and_then(|e| e.label)
        };
        assert_eq!(focused_menu_label(&rt).as_deref(), Some("Copied!"));
        press(&mut rt, Key::Down);
        assert_eq!(focused_menu_label(&rt).as_deref(), Some("Steer now"));
        press(&mut rt, Key::Down);
        assert_eq!(
            focused_menu_label(&rt).as_deref(),
            Some("Edit queued prompt")
        );
        press(&mut rt, Key::Down);
        assert_eq!(
            focused_menu_label(&rt).as_deref(),
            Some("Remove queued prompt")
        );

        // Closing the menu and widening restores focus to queued-copy-q1.
        press(&mut rt, Key::Escape);
        assert_eq!(
            focused_key(&rt).as_deref(),
            Some("queued-actions-q1:trigger")
        );
        rt.set_viewport((1000.0, 914.0), 1.0);
        settle(&mut rt);
        assert_eq!(focused_key(&rt).as_deref(), Some("queued-copy-q1"));
    });
}
