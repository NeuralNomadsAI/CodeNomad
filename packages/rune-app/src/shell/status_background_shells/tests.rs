use super::*;
use crate::files::test_http::Http;
use rune::{Env, Runtime};
use rune_theme_codenomad::layout;
use serde_json::{Value, json};

fn sample_shell(id: &str, command: &str, status: &str) -> ShellInfo {
    ShellInfo {
        id: id.into(),
        command: command.into(),
        cwd: "/repo".into(),
        shell: "/bin/bash".into(),
        file: "/tmp/sh.log".into(),
        status: status.into(),
        pid: Some(4242),
        exit_code: (status != "running").then_some(0),
        signal: None,
        metadata: Default::default(),
        started_at: Some(1_700_000_000_000),
        completed_at: None,
    }
}

fn find_a11y_node<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for child in children {
            if let Some(found) = find_a11y_node(child, key) {
                return Some(found);
            }
        }
    }
    None
}

fn is_focused(rt: &Runtime<State>, key: &str) -> bool {
    let tree = rt.accessibility_json();
    find_a11y_node(&tree, key)
        .and_then(|n| n.get("states"))
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("focused")))
}

fn click_key(rt: &mut Runtime<State>, key: &str, t: f64) {
    let el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing element {key}"));
    let [x, y, w, h] = el.target;
    rt.pointer_down(x + w * 0.5, y + h * 0.5);
    rt.pointer_up(x + w * 0.5, y + h * 0.5);
    rt.frame(t);
    rt.frame(t);
}

fn render_shells(s: &State, cx: &mut rune::Cx<State>) -> El {
    layout::render(cx, |_| {
        crate::strings::with_locale("fr", || {
            let mut layer = Vec::new();
            output_dialog_overlay(s, &mut layer);
            layout::with_overlays(col().full_width().full_height().children(view(s)), layer)
        })
    })
}

#[test]
fn debug_shell_status_s8_exit_refreshes_inventory_before_periodic_deadline() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut b = http.backend.clone();
        b.session = "ses_bg".into();
        b.session_directory = Some("/repo".into());
        let mut s = crate::init();
        s.status_services.bind(&b);
        s.status_services.online(true);
        s.status_services.show(true);
        let mut tx = Tx::default();
        let p = &mut s.status_services.background_shells;
        p.poll(0.0, false, None, &s.reads, &s.wake, &mut tx);
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "location":{"directory":"/repo"},
                    "data":[{"id":"sh_1","command":"npm run dev","status":"running",
                             "cwd":"/repo","metadata":{"sessionID":"ses_bg"}}]
                }),
            )
            .await;
        crate::files::test_http::wait(async {
            while p.loading {
                p.poll(0.1, false, None, &s.reads, &s.wake, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(p.keeps_awake());
        assert_eq!(p.items.len(), 1);
        s.status_services
            .event(&codenomad_client::transport::WorkspaceEvent::ShellExited {
                workspace_id: b.workspace.clone(),
            });
        let p = &mut s.status_services.background_shells;
        p.poll(1.0, false, None, &s.reads, &s.wake, &mut tx);
        assert!(p.loading, "shell exit did not trigger an inventory read");
        let req = http.accept().await;
        assert!(req.header.contains("/background-shells?directory=%2Frepo"));
        req.reply(200, json!({"location":{"directory":"/repo"},"data":[]}))
            .await;
        crate::files::test_http::wait(async {
            while p.loading {
                p.poll(1.1, false, None, &s.reads, &s.wake, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(p.items.is_empty());
        assert!(!p.keeps_awake());
    });
}

#[test]
fn bind_preserves_online_visible_expanded_across_session_switches() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut panel = BackgroundShellsPanel::default();
        panel.online(true);
        panel.show(true);
        panel.expanded = true;

        let mut b1 = http.backend.clone();
        b1.session = "ses_one".into();
        b1.session_directory = Some("/repo".into());
        panel.bind(&b1);
        assert!(panel.online);
        assert!(panel.visible);
        assert!(panel.expanded);
        assert!(panel.dirty);

        panel.dirty = false;
        let mut b2 = http.backend.clone();
        b2.session = "ses_two".into();
        b2.session_directory = Some("/repo/wt".into());
        panel.bind(&b2);
        assert!(panel.online);
        assert!(panel.visible);
        assert!(panel.dirty);
        assert_eq!(panel.directory.as_deref(), Some("/repo/wt"));
    });
}

#[test]
fn loads_inventory_opens_output_dialog_copies_output_and_terminates_shell() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_bg".into();
        backend.session_directory = Some("/repo".into());

        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);

        let mut tx = Tx::default();
        assert!(
            s.status_services
                .background_shells
                .poll(0.0, false, None, &s.reads, &s.wake, &mut tx)
        );
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/owned/background-shells?directory=%2Frepo"),
            "{}",
            req.header
        );
        req.reply(
            200,
            json!({
                "location": { "directory": "/repo" },
                "data": [{
                    "id": "sh_live",
                    "command": "npm run dev -- --port 3000",
                    "cwd": "/repo",
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_live.log",
                    "status": "running",
                    "pid": 1234,
                    "metadata": { "sessionID": "ses_bg" },
                    "time": { "started": 1700000000000u64 }
                }, {
                    "id": "sh_other_session",
                    "command": "npm run other",
                    "cwd": "/repo",
                    "shell": "/bin/bash",
                    "file": "/tmp/sh_other.log",
                    "status": "running",
                    "pid": 5678,
                    "metadata": { "sessionID": "ses_other" },
                    "time": { "started": 1700000000001u64 }
                }]
            }),
        )
        .await;

        for _ in 0..50 {
            if s.status_services
                .background_shells
                .poll(0.1, false, None, &s.reads, &s.wake, &mut tx)
                && !s.status_services.background_shells.items.is_empty()
            {
                break;
            }
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(s.status_services.background_shells.items.len(), 1);
        assert_eq!(s.status_services.background_shells.items[0].id, "sh_live");

        s.status_services.background_shells.open_output("sh_live");
        assert!(!s.status_services.confirm_open());
        s.status_services
            .background_shells
            .poll(0.2, false, None, &s.reads, &s.wake, &mut tx);
        let out_req = http.accept().await;
        assert!(
            out_req
                .header
                .starts_with("GET /workspaces/owned/instance/api/shell/sh_live/output?"),
            "{}",
            out_req.header
        );
        out_req
            .reply(
                200,
                json!({
                    "data": {
                        "output": "\u{001b}[32mServer listening\u{001b}[0m\n",
                        "cursor": 27,
                        "size": 27,
                        "truncated": false
                    }
                }),
            )
            .await;
        for _ in 0..50 {
            if s.status_services
                .background_shells
                .poll(0.3, false, None, &s.reads, &s.wake, &mut tx)
                && s.status_services
                    .background_shells
                    .output_dialog
                    .as_ref()
                    .is_some_and(|d| !d.loading)
            {
                break;
            }
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        let dialog = s
            .status_services
            .background_shells
            .output_dialog
            .as_ref()
            .expect("output dialog");
        assert!(dialog.output.contains("Server listening"));
        assert_eq!(dialog.cursor, 27);

        let clipboard = rune::clipboard::memory();
        let mut rt = Runtime::new(s, render_shells, (1280.0, 800.0), Env::new(true, 1.0));
        rt.use_clipboard(&clipboard);
        rt.frame(0.0);
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Sortie en arrière-plan"), "{a11y}");
        assert!(a11y.contains("Server listening"), "{a11y}");

        click_key(&mut rt, "shell-output-copy", 1.1);
        assert!(
            clipboard
                .text()
                .map(|text| text.to_string())
                .unwrap_or_default()
                .contains("Server listening")
        );

        click_key(&mut rt, "shell-output-stop", 1.2);
        let del_req = http.accept().await;
        assert!(
            del_req
                .header
                .starts_with("DELETE /workspaces/owned/instance/api/shell/sh_live?"),
            "{}",
            del_req.header
        );
        del_req.reply(204, json!({})).await;

        for _ in 0..50 {
            let mut tx2 = Tx::default();
            rt.state.status_services.background_shells.poll(
                1.5,
                false,
                None,
                &rt.state.reads,
                &rt.state.wake,
                &mut tx2,
            );
            if rt.state.status_services.background_shells.items.is_empty()
                && rt
                    .state
                    .status_services
                    .background_shells
                    .output_dialog
                    .is_none()
            {
                break;
            }
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(rt.state.status_services.background_shells.items.is_empty());
        assert!(
            rt.state
                .status_services
                .background_shells
                .output_dialog
                .is_none()
        );
    });
}

#[test]
fn output_dialog_recovers_after_offline_drop_and_resumes_polling_on_reconnect() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_rec".into();
        backend.session_directory = Some("/repo".into());

        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.background_shells.dirty = false;
        s.status_services.background_shells.directory = Some("/repo".into());
        s.status_services.background_shells.items =
            vec![sample_shell("sh_rec", "npm run dev", "running")];

        // Open dialog and start initial read, then drop offline before the response arrives.
        s.status_services.background_shells.open_output("sh_rec");
        let mut tx = Tx::default();
        s.status_services
            .background_shells
            .poll(0.1, false, None, &s.reads, &s.wake, &mut tx);
        let first_req = http.accept().await;
        s.status_services.online(false);
        s.status_services
            .background_shells
            .poll(0.2, false, None, &s.reads, &s.wake, &mut tx);
        drop(first_req);

        // While offline, loading must clear so the dialog is not permanently stuck.
        let dialog = s
            .status_services
            .background_shells
            .output_dialog
            .as_ref()
            .expect("dialog stays open offline");
        assert!(!dialog.loading);

        // Reconnect: polling must resume automatically and fetch output without reopening.
        s.status_services.online(true);
        s.status_services.background_shells.dirty = false;
        s.status_services
            .background_shells
            .poll(0.5, false, None, &s.reads, &s.wake, &mut tx);
        let resumed_req = http.accept().await;
        assert!(
            resumed_req
                .header
                .starts_with("GET /workspaces/owned/instance/api/shell/sh_rec/output?"),
            "{}",
            resumed_req.header
        );
        resumed_req
            .reply(
                200,
                json!({
                    "data": {
                        "output": "resumed line\n",
                        "cursor": 13,
                        "size": 13,
                        "truncated": false
                    }
                }),
            )
            .await;

        for _ in 0..50 {
            if s.status_services
                .background_shells
                .poll(0.6, false, None, &s.reads, &s.wake, &mut tx)
                && s.status_services
                    .background_shells
                    .output_dialog
                    .as_ref()
                    .is_some_and(|d| d.cursor == 13)
            {
                break;
            }
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        let dialog = s
            .status_services
            .background_shells
            .output_dialog
            .as_ref()
            .expect("dialog open");
        assert_eq!(dialog.output, "resumed line\n");
        assert_eq!(dialog.cursor, 13);
    });
}

#[test]
fn remove_confirm_autofocuses_cancel_dismisses_on_escape_and_returns_focus_to_trigger() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_focus".into();
        backend.session_directory = Some("/repo".into());

        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.background_shells.items =
            vec![sample_shell("sh_focus", "python app.py", "running")];

        let mut rt = Runtime::new(s, render_shells, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);

        // Clicking Trash opens the modal alertdialog and moves focus to Cancel.
        click_key(&mut rt, "background-shell-remove-sh_focus", 0.1);
        assert!(rt.state.status_services.background_shells.confirm_open());
        assert!(
            find_a11y_node(&rt.accessibility_json(), "background-shell-confirm-remove").is_some()
        );
        assert!(is_focused(&rt, "background-shell-confirm-cancel"));

        // Pressing real Escape dismisses the confirmation and restores focus to the remove button.
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        rt.frame(0.2);
        rt.frame(0.2);
        assert!(!rt.state.status_services.background_shells.confirm_open());
        assert!(
            find_a11y_node(&rt.accessibility_json(), "background-shell-confirm-remove").is_none()
        );
        assert!(is_focused(&rt, "background-shell-remove-sh_focus"));

        // Opening again and clicking Cancel also restores focus to the remove button.
        click_key(&mut rt, "background-shell-remove-sh_focus", 0.3);
        assert!(is_focused(&rt, "background-shell-confirm-cancel"));
        click_key(&mut rt, "background-shell-confirm-cancel", 0.4);
        assert!(!rt.state.status_services.background_shells.confirm_open());
        assert!(is_focused(&rt, "background-shell-remove-sh_focus"));
    });
}

#[test]
fn failed_refresh_surfaces_error_alongside_stale_rows_and_offline_clears_loading() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_err".into();
        backend.session_directory = Some("/repo".into());

        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);

        // Start a list load then go offline: loading must clear so empty offline does not stick.
        let mut tx = Tx::default();
        s.status_services
            .background_shells
            .poll(0.0, false, None, &s.reads, &s.wake, &mut tx);
        let req = http.accept().await;
        assert!(s.status_services.background_shells.loading);
        s.status_services.online(false);
        drop(req);
        assert!(!s.status_services.background_shells.loading);

        // When a refresh fails with existing rows, both the error alert and stale rows render.
        s.status_services.background_shells.items =
            vec![sample_shell("sh_stale", "cargo watch", "running")];
        s.status_services.background_shells.failed = true;
        let mut rt = Runtime::new(s, render_shells, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let a11y = rt.accessibility_json();
        assert!(find_a11y_node(&a11y, "background-shells-error").is_some());
        assert!(find_a11y_node(&a11y, "background-shell-row-sh_stale").is_some());
    });
}

#[test]
fn st20_multiline_background_shell_command_flattens_to_single_line_row_preserving_tooltip() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_multi".into();
        backend.session_directory = Some("/repo".into());

        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        let multiline = "pwsh -Command '\nWrite-Host line1\nWrite-Host line2\nWrite-Host line3\n'";
        s.status_services.background_shells.items =
            vec![sample_shell("sh_multi", multiline, "running")];

        let mut rt = Runtime::new(s, render_shells, (320.0, 640.0), Env::new(true, 1.0));
        rt.frame(0.0);

        let elements = rt.elements();
        let btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("background-shell-open-sh_multi"))
            .expect("background shell button mounted");
        assert!(
            btn.rect[3] <= 28.5,
            "ST20: multi-line shell command row must stay single-line (28px), got {:?}",
            btn.rect
        );
        let prefix = format!("{}/", btn.path);
        let row_texts: Vec<&str> = elements
            .iter()
            .filter(|el| el.path.starts_with(&prefix))
            .filter_map(|el| el.text.as_deref())
            .collect();
        assert!(
            row_texts
                .iter()
                .all(|text| !text.contains('\n') && !text.contains('\r')),
            "ST20: visible row text must flatten newlines onto 1 line: {row_texts:?}"
        );
        let running = crate::strings::with_locale("fr", || {
            t("instanceShell.backgroundProcesses.status.running")
        });
        let tooltip = format!("{multiline}\n{running}");
        assert_eq!(btn.help.as_deref(), Some(tooltip.as_str()));
        rt.state
            .status_services
            .background_shells
            .open_output("sh_multi");
        rt.frame(0.02);
        let a11y = rt.accessibility_json().to_string();
        assert!(
            a11y.contains("Write-Host line1"),
            "ST20: output dialog command pane must show the full command: {a11y}"
        );
    });
}

#[test]
fn output_dialog_stops_polling_terminal_shells_and_backs_off_on_running_errors() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_term".into();
        backend.session_directory = Some("/repo".into());

        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);
        s.status_services.background_shells.dirty = false;
        s.status_services.background_shells.directory = Some("/repo".into());
        s.status_services.background_shells.items =
            vec![sample_shell("sh_done", "cargo test", "exited")];

        // Opening output for a terminal shell performs one initial read, then stops polling.
        s.status_services.background_shells.open_output("sh_done");
        let mut tx = Tx::default();
        s.status_services
            .background_shells
            .poll(1.0, false, None, &s.reads, &s.wake, &mut tx);
        let req = http.accept().await;
        assert!(req.header.contains("/shell/sh_done/output?"));
        req.reply(
            200,
            json!({"data": {"output": "all green\n", "cursor": 10, "size": 10, "truncated": false}}),
        )
        .await;
        for _ in 0..50 {
            let mut step_tx = Tx::default();
            s.status_services.background_shells.poll(
                1.1,
                false,
                None,
                &s.reads,
                &s.wake,
                &mut step_tx,
            );
            if s.status_services
                .background_shells
                .output_dialog
                .as_ref()
                .is_some_and(|d| d.cursor == 10)
            {
                break;
            }
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        for t in [2.5, 5.0, 30.0] {
            let mut step_tx = Tx::default();
            assert!(!s.status_services.background_shells.poll(
                t,
                false,
                None,
                &s.reads,
                &s.wake,
                &mut step_tx
            ));
        }
        http.quiet().await;

        // Manual refresh still performs one read and stops again.
        s.status_services
            .background_shells
            .output_dialog
            .as_mut()
            .unwrap()
            .request_refresh();
        s.status_services
            .background_shells
            .poll(31.0, false, None, &s.reads, &s.wake, &mut tx);
        let req = http.accept().await;
        req.reply(
            200,
            json!({"data": {"output": "", "cursor": 10, "size": 10, "truncated": false}}),
        )
        .await;
        for _ in 0..50 {
            let mut step_tx = Tx::default();
            if s.status_services.background_shells.poll(
                31.1,
                false,
                None,
                &s.reads,
                &s.wake,
                &mut step_tx,
            ) {
                break;
            }
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        s.status_services
            .background_shells
            .poll(35.0, false, None, &s.reads, &s.wake, &mut tx);
        http.quiet().await;

        // Running shell with consecutive errors backs off (2s, then 4s) instead of polling at 1 Hz.
        s.status_services.background_shells.items =
            vec![sample_shell("sh_err", "npm run dev", "running")];
        s.status_services.background_shells.open_output("sh_err");
        s.status_services
            .background_shells
            .poll(40.0, false, None, &s.reads, &s.wake, &mut tx);
        http.accept().await.reply(500, json!({})).await;
        for _ in 0..50 {
            let mut step_tx = Tx::default();
            if s.status_services.background_shells.poll(
                40.0,
                false,
                None,
                &s.reads,
                &s.wake,
                &mut step_tx,
            ) && s
                .status_services
                .background_shells
                .output_dialog
                .as_ref()
                .is_some_and(|d| d.error)
            {
                break;
            }
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        // At +1.0s (ordinary 1 Hz cadence), backoff (2s) must hold off the retry.
        s.status_services
            .background_shells
            .poll(41.0, false, None, &s.reads, &s.wake, &mut tx);
        http.quiet().await;
        // At +2.0s, the first backoff retry fires; a second error pushes backoff to 4s.
        s.status_services
            .background_shells
            .poll(42.0, false, None, &s.reads, &s.wake, &mut tx);
        http.accept().await.reply(500, json!({})).await;
        for _ in 0..50 {
            let mut step_tx = Tx::default();
            if s.status_services.background_shells.poll(
                42.0,
                false,
                None,
                &s.reads,
                &s.wake,
                &mut step_tx,
            ) {
                break;
            }
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        s.status_services
            .background_shells
            .poll(44.5, false, None, &s.reads, &s.wake, &mut tx);
        http.quiet().await;
        s.status_services
            .background_shells
            .poll(46.0, false, None, &s.reads, &s.wake, &mut tx);
        let req = http.accept().await;
        assert!(req.header.contains("/shell/sh_err/output?"));
        req.reply(
            200,
            json!({"data": {"output": "ok\n", "cursor": 3, "size": 3, "truncated": false}}),
        )
        .await;
    });
}

#[test]
fn filters_shells_to_active_session_and_hides_empty_section() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_a".into();
        backend.session_directory = Some("/repo".into());

        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        s.status_services.show(true);

        let shell_for = |id: &str, session: Option<&str>| -> Value {
            let mut val = json!({
                "id": id,
                "command": format!("cmd {id}"),
                "cwd": "/repo",
                "shell": "/bin/bash",
                "file": format!("/tmp/{id}.log"),
                "status": "running",
                "pid": 42,
                "time": { "started": 1700000000000u64 }
            });
            if let Some(sid) = session {
                val["metadata"] = json!({ "sessionID": sid });
            }
            val
        };

        let mut tx = Tx::default();
        s.status_services
            .background_shells
            .poll(0.0, false, None, &s.reads, &s.wake, &mut tx);
        let req = http.accept().await;
        req.reply(
            200,
            json!({
                "location": { "directory": "/repo" },
                "data": [
                    shell_for("sh_a", Some("ses_a")),
                    shell_for("sh_b", Some("ses_b")),
                    shell_for("sh_unowned", None),
                ]
            }),
        )
        .await;
        for _ in 0..50 {
            if s.status_services
                .background_shells
                .poll(0.1, false, None, &s.reads, &s.wake, &mut tx)
                && !s.status_services.background_shells.loading
            {
                break;
            }
            platform::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(s.status_services.background_shells.items.len(), 1);
        assert_eq!(s.status_services.background_shells.items[0].id, "sh_a");
        assert!(crate::strings::with_locale("en", || view(&s)).is_some());

        // Switching to ses_b immediately refilters cached workspace shells to ses_b.
        backend.session = "ses_b".into();
        s.status_services.background_shells.switch_session(&backend);
        assert_eq!(s.status_services.background_shells.items.len(), 1);
        assert_eq!(s.status_services.background_shells.items[0].id, "sh_b");

        // Switching to ses_empty hides the section completely (no "No background shells." clutter).
        backend.session = "ses_empty".into();
        s.status_services.background_shells.switch_session(&backend);
        assert!(s.status_services.background_shells.items.is_empty());
        assert!(crate::strings::with_locale("en", || view(&s)).is_none());
    });
}

#[test]
fn location_moved_clears_stale_shells_and_watches_new_location_for_wake_lock_while_hidden() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_move".into();
        backend.session_directory = Some("/repo".into());

        let mut s = crate::init();
        s.show_chat();
        s.status_services.bind(&backend);
        s.status_services.online(true);
        // Status panel stays hidden throughout.
        s.status_services.show(false);

        let mut tx = Tx::default();
        async fn drain_poll(s: &mut State, now: f64, fallback: Option<&str>, tx: &mut Tx) {
            for _ in 0..50 {
                if s.status_services
                    .background_shells
                    .poll(now, false, fallback, &s.reads, &s.wake, tx)
                    && !s.status_services.background_shells.loading
                {
                    break;
                }
                platform::sleep(std::time::Duration::from_millis(5)).await;
            }
        }

        // Initial hidden bind check finds no running shells in /repo.
        s.status_services.background_shells.poll(
            0.0,
            false,
            Some("/repo"),
            &s.reads,
            &s.wake,
            &mut tx,
        );
        let first = http.accept().await;
        first
            .reply(
                200,
                json!({ "location": { "directory": "/repo" }, "data": [] }),
            )
            .await;
        drain_poll(&mut s, 0.1, Some("/repo"), &mut tx).await;
        assert!(!s.status_services.background_shells.keeps_awake());

        // Move the conversation to a new Location that already has a running background shell.
        s.status_services.background_shells.location_moved();
        assert!(s.status_services.background_shells.items.is_empty());
        assert!(s.status_services.background_shells.keeps_awake());

        // Hidden poll must resolve the session's new Location, list shells there,
        // and keep the wake lock while one runs.
        s.status_services.background_shells.poll(
            1.0,
            false,
            Some("/repo"),
            &s.reads,
            &s.wake,
            &mut tx,
        );
        let session_req = http.accept().await;
        assert!(session_req.header.contains("/api/session/ses_move"));
        session_req
            .reply(
                200,
                json!({ "data": { "id": "ses_move", "location": { "directory": "/wt-new" } } }),
            )
            .await;
        let moved = http.accept().await;
        assert!(
            moved.header.contains("directory=%2Fwt-new"),
            "expected moved location directory in request: {}",
            moved.header
        );
        moved
            .reply(
                200,
                json!({
                    "location": { "directory": "/wt-new" },
                    "data": [{
                        "id": "sh_wt",
                        "command": "npm run dev",
                        "cwd": "/wt-new",
                        "shell": "/bin/bash",
                        "file": "/tmp/sh_wt.log",
                        "status": "running",
                        "pid": 99,
                        "time": { "started": 1700000000000u64 },
                        "metadata": { "sessionID": "ses_move" }
                    }]
                }),
            )
            .await;
        drain_poll(&mut s, 1.1, Some("/repo"), &mut tx).await;
        assert!(s.status_services.background_shells.has_running());
        assert!(s.status_services.background_shells.keeps_awake());
        assert_eq!(s.status_services.background_shells.items.len(), 1);

        // Moving away clears stale shells immediately so old-Location rows are not retained.
        s.status_services.background_shells.location_moved();
        assert!(!s.status_services.background_shells.has_running());
        assert!(s.status_services.background_shells.items.is_empty());
        assert!(s.status_services.background_shells.keeps_awake());

        // Once the new Location reports empty, wake lock releases.
        s.status_services.background_shells.poll(
            2.0,
            false,
            Some("/repo"),
            &s.reads,
            &s.wake,
            &mut tx,
        );
        let session_req2 = http.accept().await;
        assert!(session_req2.header.contains("/api/session/ses_move"));
        session_req2
            .reply(
                200,
                json!({ "data": { "id": "ses_move", "location": { "directory": "/wt-empty" } } }),
            )
            .await;
        let empty = http.accept().await;
        assert!(empty.header.contains("directory=%2Fwt-empty"));
        empty
            .reply(
                200,
                json!({ "location": { "directory": "/wt-empty" }, "data": [] }),
            )
            .await;
        drain_poll(&mut s, 2.1, Some("/repo"), &mut tx).await;
        assert!(!s.status_services.background_shells.keeps_awake());
    });
}
