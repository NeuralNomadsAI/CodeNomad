use super::super::*;
use crate::catalog::Project;
use crate::files::test_http::{Http, Request, settle_until, wake_signal};
use codenomad_client::agent_api::{SavedPermission, SavedPermissions};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;

fn render_en(s: &State, cx: &mut rune::Cx<State>) -> El {
    layout::render(cx, |_| {
        crate::strings::with_locale("en", || col().full_width().children(view(s)))
    })
}

fn render_he(s: &State, cx: &mut rune::Cx<State>) -> El {
    layout::render(cx, |_| {
        crate::strings::with_locale("he", || col().full_width().children(view(s)))
    })
}

fn send_key(rt: &mut Runtime<State>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(1.0 / 60.0);
}

fn click_key(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("expected element `{key}`"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn find_a11y<'a>(
    node: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if node["key"].as_str() == Some(key) {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_a11y(child, key))
}

async fn accept_saved(http: &Http, expected_prefix: &str) -> Request {
    let req = http.accept().await;
    assert!(
        req.header.starts_with(expected_prefix),
        "expected `{expected_prefix}`, got `{}`",
        req.header
    );
    req
}

fn launcher_project_state(backend: &Backend) -> State {
    let project = Project {
        id: backend.workspace.clone(),
        path: "/repo".into(),
        temporary: false,
    };
    let mut s = crate::init();
    s.screen = crate::screen::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    if let Some(launcher) = s.screen.launcher_mut() {
        launcher.connection = Some(backend.clone());
        launcher.projects = vec![project.clone()];
        launcher.project = Some(project.clone());
    }
    crate::workspace::opened(&mut s, &project);
    s
}

#[test]
fn saved_rules_stay_folded_without_io_and_work_without_a_session_via_launcher_project_backend() {
    platform::block_on(async {
        let http = Http::new().await;
        let (wake, notify) = wake_signal();
        let mut s = launcher_project_state(&http.backend);
        s.wake = wake;

        let mut rt = Runtime::new(s, render_en, (360.0, 480.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.update(|s, tx| {
            crate::shell::toggle_panel(s, 1, tx);
            crate::workspace::set_right_panel_tab(s, crate::workspace::RightPanelTab::Status);
            let _ = poll(s, tx);
        });
        rt.frame(0.01);

        assert!(
            customizable_in_panel(&rt.state),
            "Permissions section must stay customizable for a sessionless project"
        );
        assert!(rt.find("status-permissions").is_some());
        assert!(
            rt.find("permission-mode").is_none(),
            "sessionless project must not render conversation permission mode toggle"
        );
        assert!(rt.find("permission-saved-toggle").is_some());
        assert!(rt.find("permission-saved-list").is_none());
        assert!(!rt.state.status_permissions.saved.open);
        assert!(!rt.state.status_permissions.settling());
        assert!(!rt.state.status_permissions.writing());
        http.quiet().await;

        // Opening via keyboard Enter dispatches GET without a directory parameter.
        rt.update(|_, tx| tx.focus("permission-saved-toggle", true));
        rt.frame(0.02);
        send_key(&mut rt, Key::Enter);
        assert!(rt.state.status_permissions.saved.open);
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let req = accept_saved(&http, "GET /api/workspaces/owned/permission/saved HTTP/").await;
        req.reply(
            200,
            json!({
                "projectId": "proj_alpha",
                "items": [
                    {
                        "id": "psv_1",
                        "action": "edit",
                        "resource": "src/*",
                        "createdMs": 1,
                        "updatedMs": 2
                    }
                ]
            }),
        )
        .await;
        settle_until(&notify, "saved rules load", || {
            let mut done = false;
            rt.update(|s, tx| {
                let _ = poll(s, tx);
                done = !s.status_permissions.saved.loading();
            });
            done
        })
        .await;
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("permission-saved-rule-0-psv_1").is_some());
        assert!(rt.find("permission-saved-empty").is_none());
        assert!(!rt.state.status_permissions.settling());
        assert!(!rt.state.status_permissions.writing());

        // Reloading into a successful empty list displays the empty state.
        click_key(&mut rt, "permission-saved-reload");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let req2 = accept_saved(&http, "GET /api/workspaces/owned/permission/saved HTTP/").await;
        req2.reply(200, json!({ "projectId": "proj_alpha", "items": [] }))
            .await;
        settle_until(&notify, "saved rules empty reload", || {
            let mut done = false;
            rt.update(|s, tx| {
                let _ = poll(s, tx);
                done = !s.status_permissions.saved.loading();
            });
            done
        })
        .await;
        rt.frame(0.04);
        assert!(rt.find("permission-saved-empty").is_some());
        assert!(rt.find("permission-saved-list").is_none());
        http.quiet().await;
    });
}

#[test]
fn saved_rules_target_exact_worktree_cancel_on_fold_and_isolate_late_responses() {
    platform::block_on(async {
        let http = Http::new().await;
        let (wake, notify) = wake_signal();
        let mut backend = http.backend.clone();
        backend.session = "ses_wt".into();
        backend.session_directory = Some("/repo/wt-feature".into());

        let mut s = launcher_project_state(&backend);
        s.wake = wake;
        s.show_chat();
        crate::workspace::bound(&mut s, &backend);
        s.status_permissions.bind(&backend);
        s.status_permissions.online(true);

        let mut rt = Runtime::new(s, render_en, (360.0, 480.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.update(|s, tx| {
            crate::shell::toggle_panel(s, 1, tx);
            crate::workspace::set_right_panel_tab(s, crate::workspace::RightPanelTab::Status);
            let _ = poll(s, tx);
        });
        rt.frame(0.01);

        // Open saved rules: must pass the exact linked worktree directory.
        click_key(&mut rt, "permission-saved-toggle");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let first_req = accept_saved(
            &http,
            "GET /api/workspaces/owned/permission/saved?directory=%2Frepo%2Fwt-feature HTTP/",
        )
        .await;
        assert!(rt.state.status_permissions.saved.loading());

        // Folding cancels the in-flight visible read immediately.
        click_key(&mut rt, "permission-saved-toggle");
        assert!(!rt.state.status_permissions.saved.open);
        assert!(!rt.state.status_permissions.saved.loading());
        first_req.disconnected().await;

        // Re-open and load wt-feature rule, then verify a late mismatched response ID is ignored.
        click_key(&mut rt, "permission-saved-toggle");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let req_wt1 = accept_saved(
            &http,
            "GET /api/workspaces/owned/permission/saved?directory=%2Frepo%2Fwt-feature HTTP/",
        )
        .await;
        req_wt1
            .reply(
                200,
                json!({
                    "projectId": "proj_wt",
                    "items": [{
                        "id": "psv_wt1",
                        "action": "shell",
                        "resource": "cargo test",
                        "createdMs": 1,
                        "updatedMs": 1
                    }]
                }),
            )
            .await;
        settle_until(&notify, "wt-feature rules load", || {
            let mut done = false;
            rt.update(|s, tx| {
                let _ = poll(s, tx);
                done = !s.status_permissions.saved.loading();
            });
            done
        })
        .await;
        assert_eq!(
            rt.state
                .status_permissions
                .saved
                .snapshot
                .as_ref()
                .map(|snap| snap.items[0].id.as_str()),
            Some("psv_wt1")
        );

        // Inject a late reply carrying an outdated request ID: must be discarded cleanly.
        rt.update(|s, tx| {
            s.status_permissions.saved.inject_reply_for_test(
                10,
                9,
                backend.clone(),
                Some("/repo/wt-feature".into()),
                Ok(SavedPermissions {
                    project_id: "proj_stale".into(),
                    items: vec![SavedPermission {
                        id: "psv_stale".into(),
                        action: "edit".into(),
                        resource: "*".into(),
                        created_ms: 1,
                        updated_ms: 1,
                    }],
                }),
            );
            assert!(poll(s, tx));
        });
        assert_eq!(
            rt.state
                .status_permissions
                .saved
                .snapshot
                .as_ref()
                .map(|snap| snap.items[0].id.as_str()),
            Some("psv_wt1"),
            "late response with stale request id must never replace active rules"
        );

        // Unconfirmed worktree placement hold clears stale rules and never falls back to root.
        let hold = crate::git::PlacementHold {
            members: std::collections::HashSet::from(["ses_wt".into()]),
            answered: true,
        };
        rt.update(|s, tx| {
            crate::git::connected_placed(s, &backend, "wt-feature");
            crate::git::hold_placement(s, hold.clone());
            let _ = poll(s, tx);
        });
        assert!(rt.state.status_permissions.saved.snapshot.is_none());
        assert!(!rt.state.status_permissions.saved.loading());
        http.quiet().await;

        // Releasing placement on a moved worktree queries the new exact worktree directory.
        let mut moved = backend.clone();
        moved.session_directory = Some("/repo/wt-next".into());
        rt.update(|s, tx| {
            crate::git::release_placement(s, &backend.base, &hold);
            crate::git::connected_placed(s, &moved, "wt-next");
            s.status_permissions.bind(&moved);
            s.status_permissions.online(true);
            assert!(poll(s, tx));
        });
        let req_wt2 = accept_saved(
            &http,
            "GET /api/workspaces/owned/permission/saved?directory=%2Frepo%2Fwt-next HTTP/",
        )
        .await;
        req_wt2
            .reply(200, json!({ "projectId": "proj_wt", "items": [] }))
            .await;
        settle_until(&notify, "wt-next rules load", || {
            let mut done = false;
            rt.update(|s, tx| {
                let _ = poll(s, tx);
                done = !s.status_permissions.saved.loading();
            });
            done
        })
        .await;
        assert_eq!(
            rt.state
                .status_permissions
                .saved
                .snapshot
                .as_ref()
                .map(|snap| snap.items.len()),
            Some(0)
        );
        http.quiet().await;
    });
}

#[test]
fn saved_rules_refusal_clears_displayed_rules_and_keeps_all_error_categories_distinct() {
    platform::block_on(async {
        let http = Http::new().await;
        let (wake, notify) = wake_signal();
        let mut s = launcher_project_state(&http.backend);
        s.wake = wake;

        let mut rt = Runtime::new(s, render_en, (360.0, 480.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.update(|s, tx| {
            crate::shell::toggle_panel(s, 1, tx);
            crate::workspace::set_right_panel_tab(s, crate::workspace::RightPanelTab::Status);
            let _ = poll(s, tx);
        });
        rt.frame(0.01);

        // 1. Successful read populates displayed rules.
        click_key(&mut rt, "permission-saved-toggle");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let ok_req = accept_saved(&http, "GET /api/workspaces/owned/permission/saved HTTP/").await;
        ok_req
            .reply(
                200,
                json!({
                    "projectId": "proj_1",
                    "items": [{
                        "id": "psv_1",
                        "action": "edit",
                        "resource": "src/*",
                        "createdMs": 1,
                        "updatedMs": 1
                    }]
                }),
            )
            .await;
        settle_until(&notify, "initial saved rules", || {
            let mut done = false;
            rt.update(|s, tx| {
                let _ = poll(s, tx);
                done = !s.status_permissions.saved.loading();
            });
            done
        })
        .await;
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("permission-saved-rule-0-psv_1").is_some());

        // 2. Reload returns 403 Forbidden (even with "global" in server text): must clear rules
        //    and show a generic access-denied message without inferring global scope.
        let cases: &[(u16, serde_json::Value, &str, &str)] = &[
            (
                403,
                json!({ "error": "Global scope not allowed", "code": "global_scope_not_allowed" }),
                "permissions.saved.forbidden",
                "Access to saved rules was denied.",
            ),
            (
                401,
                json!({ "error": "Unauthorized" }),
                "permissions.saved.unauthorized",
                "Authentication required.",
            ),
            (
                501,
                json!({ "error": "Unsupported", "code": "unsupported" }),
                "permissions.saved.unavailable",
                "Saved rules aren’t available on this server.",
            ),
            (
                404,
                json!({ "error": "Workspace not found" }),
                "permissions.saved.workspaceUnavailable",
                "Project is no longer available.",
            ),
            (
                413,
                json!({ "error": "Too large", "code": "too_large" }),
                "permissions.saved.tooLarge",
                "Too many saved rules to display.",
            ),
            (
                503,
                json!({ "error": "Temporary outage" }),
                "permissions.saved.error",
                "Couldn’t load saved rules.",
            ),
        ];

        for (index, (status, body, expected_key, expected_text)) in cases.iter().enumerate() {
            let trigger = if index == 0 {
                "permission-saved-reload"
            } else {
                "permission-saved-retry"
            };
            click_key(&mut rt, trigger);
            rt.update(|s, tx| {
                assert!(poll(s, tx));
            });
            let req = accept_saved(&http, "GET /api/workspaces/owned/permission/saved HTTP/").await;
            req.reply(*status, body.clone()).await;
            settle_until(&notify, expected_key, || {
                let mut done = false;
                rt.update(|s, tx| {
                    let _ = poll(s, tx);
                    done = !s.status_permissions.saved.loading();
                });
                done
            })
            .await;
            rt.frame(0.03 + index as f64 * 0.01);

            assert!(
                rt.state.status_permissions.saved.snapshot.is_none(),
                "error {status} must clear displayed rules"
            );
            assert!(rt.find("permission-saved-rule-0-psv_1").is_none());
            assert!(rt.find("permission-saved-list").is_none());
            assert!(
                rt.find("permission-saved-empty").is_none(),
                "error {status} must never show empty-list state"
            );
            assert_eq!(
                rt.state.status_permissions.saved.error_key(),
                Some(*expected_key)
            );
            let error_el = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("permission-saved-error"))
                .expect("error message element");
            assert_eq!(error_el.text.as_deref(), Some(*expected_text));
            if *status == 403 {
                assert!(
                    !expected_text.to_ascii_lowercase().contains("global"),
                    "Forbidden copy must stay generic without inferring global scope"
                );
            }
            assert!(rt.find("permission-saved-retry").is_some());
        }

        // 3. Final Retry recovers cleanly back to a populated list.
        click_key(&mut rt, "permission-saved-retry");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let recover = accept_saved(&http, "GET /api/workspaces/owned/permission/saved HTTP/").await;
        recover
            .reply(
                200,
                json!({
                    "projectId": "proj_1",
                    "items": [{
                        "id": "psv_2",
                        "action": "read",
                        "resource": "README.md",
                        "createdMs": 3,
                        "updatedMs": 3
                    }]
                }),
            )
            .await;
        settle_until(&notify, "retry recovery", || {
            let mut done = false;
            rt.update(|s, tx| {
                let _ = poll(s, tx);
                done = !s.status_permissions.saved.loading();
            });
            done
        })
        .await;
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("permission-saved-error").is_none());
        assert!(rt.find("permission-saved-rule-0-psv_2").is_some());
        http.quiet().await;
    });
}

#[test]
fn saved_rules_virtualize_2000_items_with_keyboard_touch_and_rtl() {
    let mut backend = platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap();
    backend.workspace = "owned".into();
    let mut s = launcher_project_state(&backend);
    s.status_permissions.saved.open = true;
    s.status_permissions.saved.visible = true;
    s.status_permissions.saved.snapshot = Some(SavedPermissions {
        project_id: "proj_big".into(),
        items: (0..2_000)
            .map(|i| SavedPermission {
                id: format!("psv_{i}"),
                action: "edit".into(),
                resource: format!("packages/pkg_{i}/src/**"),
                created_ms: i as u64,
                updated_ms: i as u64,
            })
            .collect(),
    });
    s.status_permissions.saved.version = 1;

    let mut rt = Runtime::new(s, render_he, (360.0, 520.0), Env::new(true, 1.0));
    rt.set_touch_controls(true);
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }

    let list_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("permission-saved-list"))
        .expect("saved rules list viewport");
    assert!(
        list_el.target[3] <= 240.5,
        "2000-item viewport must stay bounded, got {}",
        list_el.target[3]
    );
    assert!(rt.find("permission-saved-rule-0-psv_0").is_some());
    assert!(
        rt.find("permission-saved-rule-1999-psv_1999").is_none(),
        "tail item must stay virtualized offscreen"
    );

    let els = rt.elements();
    let toggle = els
        .iter()
        .find(|el| el.key.as_deref() == Some("permission-saved-toggle"))
        .expect("saved disclosure trigger");
    let reload = els
        .iter()
        .find(|el| el.key.as_deref() == Some("permission-saved-reload"))
        .expect("saved reload button");
    assert!(toggle.target[3] >= 44.0, "touch disclosure height >= 44px");
    assert!(
        reload.target[2] >= 44.0 && reload.target[3] >= 44.0,
        "touch reload button >= 44x44px"
    );

    let tree = rt.accessibility_json();
    let trigger = find_a11y(&tree, "permission-saved-toggle").expect("disclosure a11y node");
    assert_eq!(trigger["role"].as_str(), Some("button"));
    assert!(
        trigger["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "expanded")),
        "{trigger}"
    );
    assert!(
        trigger["label"]
            .as_str()
            .is_some_and(|label| label.contains("2000")),
        "{trigger}"
    );

    // Space collapses the disclosure and unmounts the virtualized list.
    rt.update(|_, tx| tx.focus("permission-saved-toggle", true));
    rt.frame(0.1);
    send_key(&mut rt, Key::Text(" ".into()));
    assert!(!rt.state.status_permissions.saved.open);
    assert!(rt.find("permission-saved-list").is_none());
}
