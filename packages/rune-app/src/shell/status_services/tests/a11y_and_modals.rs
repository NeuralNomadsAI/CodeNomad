use super::*;
use crate::{files::test_http::Http, strings::t};
use rune::{Env, Runtime};

#[test]
fn timer_transitions_update_a11y_at_rest_and_escape_restores_focus() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 10.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        // Add source -> enters 120s Installing state.
        s.status_services.plugins.open_add();
        s.status_services.plugins.add_spec = rune::TextEdit::new("@acme/pending@1.0.0");
        s.status_services.plugins.submit_add(&s.wake);
        http.accept()
            .await
            .reply(
                200,
                json!({ "scope": "global", "spec": "@acme/pending@1.0.0", "reloadPending": true }),
            )
            .await;
        poll_until(&mut s, 10.0, |s| s.status_services.plugins.reading());
        let mut with_pending = sample_controls_snapshot("/repo/a", false, false, Some(REV_A));
        with_pending["configured"]["sources"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "target": "@acme/pending@1.0.0",
                "scope": "global",
                "path": "/home/opencode.jsonc",
                "entryIndex": 1,
                "expectedRevision": REV_A
            }));
        http.accept().await.reply(200, with_pending).await;
        poll_until(&mut s, 10.0, |s| {
            !s.status_services.plugins.reading() && !s.status_services.plugins.write_unconfirmed
        });

        layout::with_source_palette(|| {
            let mut rt = Runtime::new(
                s,
                |s, cx| {
                    layout::render(cx, |_| {
                        let (content, overlays) =
                            status_panel::collect_overlays(&Default::default(), || {
                                col()
                                    .full_width()
                                    .full_height()
                                    .scroll(rune::ScrollSpec {
                                        stick_bottom: false,
                                    })
                                    .children(view(s))
                                    .child(rune::el().full_height())
                            });
                        layout::with_overlays(content, overlays)
                    })
                },
                (360.0, 620.0),
                Env::new(false, 1.0),
            );
            rt.frame(10.0);
            let is_focused = |rt: &Runtime<State>, key: &str| {
                rt.elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref() == Some(key))
            };
            let before_modal = rt.accessibility_json();
            let installing = t("instanceServiceStatus.plugins.sources.pendingLabel");
            assert!(
                before_modal.to_string().contains(installing),
                "{before_modal}"
            );

            // A plugin menu is separately announced, closes on Escape, and returns focus.
            let trigger = "plugin-actions-ctrl:acme-plugin";
            let menu = "plugin-menu-ctrl:acme-plugin-menu";
            let key = |key| rune::KeyEvent {
                key,
                mods: rune::Mods::default(),
            };
            rt.update(|_, tx| tx.focus(trigger, true));
            rt.frame(10.0);
            rt.key(key(rune::Key::Down));
            rt.frame(10.0);
            let tree = rt.accessibility_json();
            let popup = node(&tree, menu).expect("open plugin actions");
            assert_eq!(
                popup["name"],
                t("instanceServiceStatus.plugins.sources.actions").replace("{name}", "acme-plugin")
            );
            assert_eq!(popup["role"], "menu");
            assert!(is_focused(&rt, "plugin-pkg-@acme/plugin"));
            rt.key(key(rune::Key::Escape));
            rt.frame(10.0);
            assert!(node(&rt.accessibility_json(), menu).is_none());
            assert!(is_focused(&rt, trigger));

            rt.key(key(rune::Key::Up));
            rt.frame(10.0);
            assert!(is_focused(&rt, "plugin-src-refresh-ctrl:acme-plugin"));
            rt.pointer_down(2.0, 2.0);
            rt.pointer_up(2.0, 2.0);
            rt.frame(10.0);
            assert!(node(&rt.accessibility_json(), menu).is_none());

            // Open row overflow menu, then open confirmation from the Remove item via keyboard Enter.
            rt.update(|_, tx| tx.focus("plugin-actions-ctrl:acme-plugin", true));
            rt.frame(10.0);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(10.0);
            rt.key(key(rune::Key::Down));
            rt.frame(10.0);
            assert!(is_focused(&rt, "plugin-remove-global-@acme/plugin"));
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(10.0);
            rt.frame(10.0);
            assert!(is_focused(&rt, "plugins-remove-cancel"));
            let is_disabled = |el: &rune::rune_json::Value| {
                el["states"]
                    .as_array()
                    .is_some_and(|states| states.iter().any(|s| s == "disabled"))
            };
            let before = rt.accessibility_json();
            let confirm_before = node(&before, "plugins-remove-confirm").expect("confirm button");
            assert!(is_disabled(confirm_before), "{before}");

            // Before 0.6s: poll returns false (no unnecessary redraw) and schedules wakeup.
            assert!(!poll_at(&mut rt.state, 10.3));
            // At +0.6s with NO user input: poll reports changed=true and confirm button enables in a11y.
            assert!(poll_at(&mut rt.state, 10.65));
            rt.update(|_, _| {});
            rt.frame(10.65);
            let ready = rt.accessibility_json();
            let confirm_ready = node(&ready, "plugins-remove-confirm").expect("confirm button");
            assert!(!is_disabled(confirm_ready), "{ready}");
            // Subsequent idle poll before expiry does not spin.
            assert!(!poll_at(&mut rt.state, 10.7));

            // Real Escape key closes confirmation and restores keyboard focus to the overflow trigger.
            rt.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: rune::Mods::default(),
            });
            rt.frame(10.7);
            rt.frame(10.7);
            assert!(node(&rt.accessibility_json(), "plugins-remove-dialog").is_none());
            assert!(is_focused(&rt, "plugin-actions-ctrl:acme-plugin"));

            // At +121s with NO user input: poll reports changed=true and Installing becomes Not confirmed.
            assert!(poll_at(&mut rt.state, 131.0));
            rt.update(|_, _| {});
            rt.frame(131.0);
            let expired = rt.accessibility_json();
            let unconfirmed = t("instanceServiceStatus.plugins.sources.unconfirmedLabel");
            assert!(expired.to_string().contains(unconfirmed), "{expired}");
            let source = "src:@acme/pending@1.0.0";
            let source_trigger = format!("plugin-actions-{source}");
            rt.update(|_, tx| tx.focus(&source_trigger, true));
            rt.frame(131.0);
            rt.key(key(rune::Key::Enter));
            rt.frame(131.0);
            let expired_menu = rt.accessibility_json();
            assert!(
                node(&expired_menu, "plugin-src-refresh-src:@acme/pending@1.0.0").is_some(),
                "{expired_menu}"
            );
            let row = |rt: &Runtime<State>| rt.presented("plugin-row-acme-plugin").unwrap().0[1];
            let before = row(&rt);
            rt.wheel(2.0, 80.0, -45.0);
            rt.frame(131.25);
            rt.frame(131.4);
            assert!(
                node(
                    &rt.accessibility_json(),
                    &format!("plugin-menu-{source}-menu")
                )
                .is_none()
            );
            assert!(row(&rt) < before, "the first wheel moves the Status list");
            assert!(!poll_at(&mut rt.state, 131.5));
        });
    });
}

#[test]
fn remove_confirm_modal_traps_focus_has_description_and_restores_focus_on_expiry() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session_directory = Some("/repo/a".into());

        let mut s = init_folded();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.plugins.expanded = true;
        assert!(poll_at(&mut s, 10.0));
        http.accept()
            .await
            .reply(
                200,
                sample_controls_snapshot("/repo/a", false, false, Some(REV_A)),
            )
            .await;
        poll_until(&mut s, 10.0, |s| {
            s.status_services.plugins.snapshot.is_some()
        });

        layout::with_source_palette(|| {
            let mut rt = Runtime::new(s, render, (360.0, 620.0), Env::new(false, 1.0));
            rt.frame(10.0);
            let is_focused = |rt: &Runtime<State>, key: &str| {
                rt.elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref() == Some(key))
            };
            assert!(!super::super::super::shortcuts::modal_open(&rt.state));

            rt.update(|_, tx| tx.focus("plugin-actions-ctrl:acme-plugin", true));
            rt.frame(10.0);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(10.0);
            rt.update(|_, tx| tx.focus("plugin-remove-global-@acme/plugin", true));
            rt.frame(10.0);
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: rune::Mods::default(),
            });
            rt.frame(10.0);
            rt.frame(10.0);
            assert!(super::super::super::shortcuts::modal_open(&rt.state));
            assert!(is_focused(&rt, "plugins-remove-cancel"));

            // Accessible alertdialog carries the remove warning in its description.
            let tree = rt.accessibility_json();
            let dialog = node(&tree, "plugins-remove-dialog").expect("alertdialog");
            assert_eq!(dialog["role"], "alert-dialog");
            assert!(
                dialog["description"].as_str().is_some_and(
                    |d| d.contains(t("instanceServiceStatus.plugins.sources.removeWarning"))
                ),
                "{dialog}"
            );

            // Enable confirm button at +0.65s, then verify Tab and Shift+Tab trap focus inside the modal.
            assert!(poll_at(&mut rt.state, 10.65));
            rt.update(|_, _| {});
            rt.frame(10.65);

            rt.key(rune::KeyEvent {
                key: rune::Key::Tab,
                mods: rune::Mods::default(),
            });
            rt.frame(10.65);
            assert!(is_focused(&rt, "plugins-remove-confirm"));

            rt.key(rune::KeyEvent {
                key: rune::Key::Tab,
                mods: rune::Mods::default(),
            });
            rt.frame(10.65);
            assert!(is_focused(&rt, "plugins-remove-cancel"));

            rt.key(rune::KeyEvent {
                key: rune::Key::Tab,
                mods: rune::Mods {
                    shift: true,
                    ..rune::Mods::default()
                },
            });
            rt.frame(10.65);
            assert!(is_focused(&rt, "plugins-remove-confirm"));

            // Natural 120s expiry dismisses the dialog and restores focus to the overflow trigger.
            rt.update(|st, tx| {
                assert!(
                    st.status_services
                        .plugins
                        .poll(131.0, &st.reads, &st.wake, tx)
                );
            });
            rt.frame(131.0);
            rt.frame(131.0);
            assert!(!super::super::super::shortcuts::modal_open(&rt.state));
            assert!(node(&rt.accessibility_json(), "plugins-remove-dialog").is_none());
            assert!(is_focused(&rt, "plugin-actions-ctrl:acme-plugin"));
        });
    });
}
