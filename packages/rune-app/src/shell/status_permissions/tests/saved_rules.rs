use super::super::*;
use crate::catalog::Project;
use crate::files::test_http::{Http, Request, settle_until, wake_signal};
use codenomad_client::{
    agent_api::{SavedPermission, SavedPermissions},
    git::{Repository, Worktree, Worktrees},
};
use rune::{Env, Key, KeyEvent, Mods, Runtime, TouchPhase};
use serde_json::json;
use std::collections::HashSet;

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
        assert!(rt.state.status_permissions.saved.is_idle());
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
        crate::git::connected_placed(&mut s, &backend, "wt-feature");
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

        // Folding cancels the in-flight visible read immediately on the wire.
        click_key(&mut rt, "permission-saved-toggle");
        assert!(!rt.state.status_permissions.saved.open);
        assert!(!rt.state.status_permissions.saved.loading());
        first_req.disconnected().await;

        // Re-open and load wt-feature rule.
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
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("permission-saved-rule-0-psv_wt1").is_some());

        // Start a reload on wt-feature and hold it open while switching target to wt-next.
        click_key(&mut rt, "permission-saved-reload");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let late_req = accept_saved(
            &http,
            "GET /api/workspaces/owned/permission/saved?directory=%2Frepo%2Fwt-feature HTTP/",
        )
        .await;

        // Switch target before poll(): render must stop showing wt-feature's snapshot immediately.
        // While Git owner is still on wt-feature (misaligned), poll must pause without querying root.
        let mut moved = backend.clone();
        moved.session_directory = Some("/repo/wt-next".into());
        rt.update(|s, _| {
            s.status_permissions.bind(&moved);
            s.status_permissions.online(true);
        });
        rt.frame(0.05);
        assert!(
            rt.find("permission-saved-rule-0-psv_wt1").is_none(),
            "stale rules from previous worktree must not render before next poll"
        );
        assert!(rt.find("permission-saved-loading").is_some());

        // Polling while Git owner is still misaligned cancels late_req and sends zero requests.
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        assert!(!rt.state.status_permissions.saved.loading());
        http.quiet().await;

        // Once Git owner aligns to wt-next, polling dispatches wt-next.
        rt.update(|s, tx| {
            crate::git::connected_placed(s, &moved, "wt-next");
            assert!(poll(s, tx));
        });
        let req_wt2 = accept_saved(
            &http,
            "GET /api/workspaces/owned/permission/saved?directory=%2Frepo%2Fwt-next HTTP/",
        )
        .await;

        // Attempt a late reply on the abandoned wt-feature request; wt-next must remain isolated.
        let _ = late_req
            .try_reply(
                200,
                json!({
                    "projectId": "proj_stale",
                    "items": [{
                        "id": "psv_stale",
                        "action": "edit",
                        "resource": "*",
                        "createdMs": 1,
                        "updatedMs": 1
                    }]
                }),
            )
            .await;
        req_wt2
            .reply(
                200,
                json!({
                    "projectId": "proj_wt",
                    "items": [{
                        "id": "psv_wt2",
                        "action": "edit",
                        "resource": "docs/*",
                        "createdMs": 2,
                        "updatedMs": 2
                    }]
                }),
            )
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
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.find("permission-saved-rule-0-psv_wt2").is_some());
        assert!(rt.find("permission-saved-rule-0-psv_stale").is_none());

        // Unconfirmed worktree placement hold clears rules and never falls back to root.
        let hold = crate::git::PlacementHold {
            members: HashSet::from(["ses_wt".into()]),
            answered: true,
        };
        rt.update(|s, tx| {
            crate::git::connected_placed(s, &moved, "wt-next");
            crate::git::hold_placement(s, hold.clone());
            let _ = poll(s, tx);
        });
        assert!(rt.state.status_permissions.saved.snapshot.is_none());
        assert!(!rt.state.status_permissions.saved.loading());
        http.quiet().await;

        // Removing the conversation's linked worktree checkout refuses locally without root fallback.
        rt.update(|s, tx| {
            crate::git::release_placement(s, &moved.base, &hold);
            crate::git::fixture_inventory(
                s,
                Worktrees {
                    repository: Repository::Git,
                    trees: vec![Worktree {
                        slug: "root".into(),
                        label: None,
                        directory: "/repo".into(),
                        service_directory: None,
                        branch: Some("main".into()),
                        head: None,
                        missing: false,
                    }],
                    default_directory: None,
                    non_removable: HashSet::new(),
                },
            );
            let _ = poll(s, tx);
        });
        rt.frame(0.08);
        assert!(rt.state.status_permissions.saved.snapshot.is_none());
        assert_eq!(
            rt.state.status_permissions.saved.error_key(),
            Some("permissions.saved.workspaceUnavailable")
        );
        assert!(rt.find("permission-saved-error").is_some());
        assert!(rt.find("permission-saved-empty").is_none());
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

        // 2. Reload returns every distinct failure category; each clears rules and never shows empty.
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
            if *status == 401 {
                assert!(
                    rt.state
                        .screen
                        .launcher()
                        .is_some_and(|launcher| launcher.authentication_required),
                    "401 must trigger shell::handle_unauthorized"
                );
                // Re-polling while authentication_required stays true preserves the auth message.
                rt.update(|s, tx| {
                    let _ = poll(s, tx);
                });
                rt.frame(0.08);
                assert_eq!(
                    rt.state.status_permissions.saved.error_key(),
                    Some("permissions.saved.unauthorized")
                );
                assert!(rt.find("permission-saved-error").is_some());
                // Simulate re-authentication before continuing to the remaining error cases.
                rt.update(|s, _| {
                    if let Some(launcher) = s.screen.launcher_mut() {
                        launcher.authentication_required = false;
                    }
                });
                rt.frame(0.09);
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
fn saved_rules_clear_and_block_reloads_while_authentication_keeps_chat_mounted() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut s = launcher_project_state(&http.backend);
        s.show_chat();
        crate::workspace::bound(&mut s, &http.backend);
        crate::git::connected_placed(&mut s, &http.backend, "root");
        s.status_permissions.bind(&http.backend);
        s.status_permissions.online(true);
        s.status_permissions.saved.fixture_loaded(
            http.backend.clone(),
            None,
            SavedPermissions {
                project_id: "proj_auth".into(),
                items: vec![],
            },
        );
        s.screen.launcher_mut().unwrap().authentication_required = true;
        s.status_permissions.saved.retry();
        let plan = saved::inspect_for_poll(&s);
        s.status_permissions
            .saved
            .apply_poll(true, plan, &s.reads, &s.wake);
        assert!(s.status_permissions.saved.snapshot.is_none());
        assert!(!s.status_permissions.saved.loading());
        assert_eq!(
            s.status_permissions.saved.error_key(),
            Some("permissions.saved.unauthorized")
        );
        http.quiet().await;
    });
}

#[test]
fn saved_rules_preserve_conversation_permission_mode_state_and_controls() {
    platform::block_on(async {
        let http = Http::new().await;
        let (wake, notify) = wake_signal();
        let mut backend = http.backend.clone();
        backend.session = "ses_mode".into();
        let attest_backend = backend.clone();
        let attestation = tokio::spawn(async move { attest_backend.attest_server().await });
        let meta = http.accept().await;
        assert!(meta.header.starts_with("GET /api/meta HTTP/"));
        meta.reply(
            200,
            json!({"serverId":"srv-mode", "apiContract":1, "capabilities":["conversation-permissions"]}),
        )
        .await;
        attestation.await.unwrap().unwrap();

        let mut s = launcher_project_state(&backend);
        s.wake = wake;
        s.show_chat();
        crate::workspace::bound(&mut s, &backend);
        crate::git::connected(&mut s, &backend);
        s.status_permissions.bind(&backend);
        s.status_permissions.online(true);
        s.status_permissions.confirmed = Some(Snapshot {
            mode: Mode::Supervised,
            root: None,
        });
        s.status_permissions.dirty = false;

        let mut rt = Runtime::new(s, render_en, (360.0, 520.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.update(|s, tx| {
            crate::shell::toggle_panel(s, 1, tx);
            crate::workspace::set_right_panel_tab(s, crate::workspace::RightPanelTab::Status);
            s.status_permissions.visible = true;
            s.status_permissions.dirty = false;
        });
        rt.frame(0.01);

        // Both permission-mode toggle and folded saved-rules disclosure render together.
        assert!(rt.find("permission-mode").is_some());
        assert!(rt.find("permission-mode-info").is_some());
        assert!(rt.find("permission-saved-toggle").is_some());

        // Expanding saved rules and hitting 403 must leave conversation mode intact.
        click_key(&mut rt, "permission-saved-toggle");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let req = accept_saved(&http, "GET /api/workspaces/owned/permission/saved HTTP/").await;
        req.reply(403, json!({ "error": "Denied" })).await;
        settle_until(&notify, "saved rules 403 beside mode", || {
            let mut done = false;
            rt.update(|s, tx| {
                let _ = poll(s, tx);
                done = !s.status_permissions.saved.loading();
            });
            done
        })
        .await;
        rt.frame(0.03);

        assert_eq!(
            rt.state
                .status_permissions
                .confirmed
                .as_ref()
                .map(|snap| snap.mode),
            Some(Mode::Supervised)
        );
        assert!(rt.state.status_permissions.available());
        assert!(!rt.state.status_permissions.settling());
        assert!(!rt.state.status_permissions.writing());
        assert!(rt.find("permission-mode").is_some());
        assert!(rt.find("permission-saved-error").is_some());
        http.quiet().await;
    });
}

#[test]
fn saved_rules_virtualize_2000_items_with_keyboard_touch_and_rtl() {
    let mut backend = platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap();
    backend.workspace = "owned".into();
    let mut s = launcher_project_state(&backend);
    s.status_permissions.saved.fixture_loaded(
        backend,
        None,
        SavedPermissions {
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
        },
    );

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
    assert_eq!(list_el.role, "region");
    assert!(
        list_el.scroll_axes[1],
        "saved rules viewport must scroll vertically"
    );
    assert!(rt.find("permission-saved-rule-0-psv_0").is_some());
    assert!(
        rt.find("permission-saved-rule-1999-psv_1999").is_none(),
        "tail item must stay virtualized offscreen"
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
        trigger["name"]
            .as_str()
            .is_some_and(|name| name.contains("2000")),
        "{trigger}"
    );
    let reload = find_a11y(&tree, "permission-saved-reload").expect("reload a11y node");
    assert_eq!(reload["role"].as_str(), Some("button"));
    assert!(
        reload["name"].as_str().is_some_and(|name| !name.is_empty()),
        "{reload}"
    );

    // Real touch tap on reload in touch RTL mode requests a reload without collapsing.
    let (rx, ry) = rt
        .find("permission-saved-reload")
        .expect("saved reload button");
    rt.touch(1, TouchPhase::Started, rx, ry, 0.1);
    rt.touch(1, TouchPhase::Ended, rx, ry, 0.12);
    rt.frame(0.02);
    assert!(rt.touch_controls(), "touch tap must keep touch mode active");
    assert!(
        rt.state.status_permissions.saved.dirty,
        "tapping reload in touch RTL mode must request a reload"
    );
    assert!(
        rt.state.status_permissions.saved.open,
        "tapping reload in touch RTL mode must not collapse saved rules disclosure"
    );

    // Space collapses the disclosure and unmounts the virtualized list.
    rt.update(|_, tx| tx.focus("permission-saved-toggle", true));
    rt.frame(0.1);
    send_key(&mut rt, Key::Text(" ".into()));
    assert!(!rt.state.status_permissions.saved.open);
    assert!(rt.find("permission-saved-list").is_none());
    let collapsed_tree = rt.accessibility_json();
    let collapsed_trigger =
        find_a11y(&collapsed_tree, "permission-saved-toggle").expect("collapsed a11y node");
    assert!(
        collapsed_trigger["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "collapsed")),
        "{collapsed_trigger}"
    );

    // A real touch tap reopens the collapsed disclosure in touch RTL mode.
    let (tx_x, tx_y) = rt
        .find("permission-saved-toggle")
        .expect("collapsed disclosure trigger");
    rt.touch(2, TouchPhase::Started, tx_x, tx_y, 0.2);
    rt.touch(2, TouchPhase::Ended, tx_x, tx_y, 0.22);
    rt.frame(0.02);
    assert!(rt.touch_controls(), "touch tap must keep touch mode active");
    assert!(
        rt.state.status_permissions.saved.open,
        "touch tap must reopen saved rules disclosure"
    );
}

#[test]
fn saved_rules_hide_and_show_during_reload_restarts_cancelled_read() {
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

        // 1. Open and load an initial rule snapshot.
        click_key(&mut rt, "permission-saved-toggle");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let req1 = accept_saved(&http, "GET /api/workspaces/owned/permission/saved HTTP/").await;
        req1.reply(
            200,
            json!({
                "projectId": "proj_1",
                "items": [{
                    "id": "psv_old",
                    "action": "edit",
                    "resource": "old/*",
                    "createdMs": 1,
                    "updatedMs": 1
                }]
            }),
        )
        .await;
        settle_until(&notify, "initial snapshot", || {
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
        assert!(rt.find("permission-saved-rule-0-psv_old").is_some());

        // 2. Start a reload while the snapshot is populated, then hide the panel mid-flight.
        click_key(&mut rt, "permission-saved-reload");
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        let inflight_reload =
            accept_saved(&http, "GET /api/workspaces/owned/permission/saved HTTP/").await;
        assert!(rt.state.status_permissions.saved.loading());
        assert!(rt.state.status_permissions.saved.snapshot.is_some());

        rt.update(|s, tx| {
            crate::shell::toggle_panel(s, 1, tx);
            assert!(poll(s, tx));
        });
        assert!(!rt.state.status_permissions.saved.loading());
        assert!(rt.state.status_permissions.saved.dirty);
        inflight_reload.disconnected().await;

        // 3. Re-showing the panel restarts the cancelled reload even though a snapshot existed.
        rt.update(|s, tx| {
            crate::shell::toggle_panel(s, 1, tx);
            assert!(poll(s, tx));
        });
        let resumed = accept_saved(&http, "GET /api/workspaces/owned/permission/saved HTTP/").await;
        resumed
            .reply(
                200,
                json!({
                    "projectId": "proj_1",
                    "items": [{
                        "id": "psv_fresh",
                        "action": "shell",
                        "resource": "cargo test",
                        "createdMs": 2,
                        "updatedMs": 2
                    }]
                }),
            )
            .await;
        settle_until(&notify, "resumed reload", || {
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
        assert!(rt.find("permission-saved-rule-0-psv_fresh").is_some());
        assert!(rt.find("permission-saved-rule-0-psv_old").is_none());

        // 4. launcher.pending clears rules and pauses without issuing any read.
        rt.update(|s, tx| {
            if let Some(launcher) = s.screen.launcher_mut() {
                launcher.pending = true;
            }
            assert!(poll(s, tx));
        });
        assert!(rt.state.status_permissions.saved.snapshot.is_none());
        assert!(!rt.state.status_permissions.saved.loading());
        http.quiet().await;

        // 5. Revoked attestation clears state and refuses to send any read.
        rt.update(|s, _| {
            if let Some(launcher) = s.screen.launcher_mut() {
                launcher.pending = false;
                if let Some(conn) = launcher.connection.as_ref() {
                    conn.client.require_attestation();
                }
            }
        });
        let attest_probe = http.backend.clone();
        let attest_task = tokio::spawn(async move { attest_probe.attest_server().await });
        let meta1 = http.accept().await;
        meta1
            .reply(200, json!({"serverId":"srv-a","apiContract":1}))
            .await;
        attest_task.await.unwrap().unwrap();
        let mismatch_probe = http.backend.clone();
        let mismatch_task = tokio::spawn(async move { mismatch_probe.attest_server().await });
        let meta2 = http.accept().await;
        meta2
            .reply(200, json!({"serverId":"srv-b","apiContract":1}))
            .await;
        assert!(mismatch_task.await.unwrap().is_err());
        assert!(http.backend.client.attestation_revoked());

        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        rt.frame(0.15);
        assert!(rt.state.status_permissions.saved.snapshot.is_none());
        assert_eq!(
            rt.state.status_permissions.saved.error_key(),
            Some("permissions.saved.error")
        );
        assert!(rt.find("permission-saved-error").is_some());
        http.quiet().await;
    });
}
