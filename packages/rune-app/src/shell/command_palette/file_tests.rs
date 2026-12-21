use super::{
    EntryId, FIELD, open, palette_open, poll,
    targets::{Group, file_item_key, visible_entries},
    tests::{primary_mods, runtime, search_active_descendant, send_key, settle},
};
use crate::{Screen, State, catalog::Project, files::test_http as http, init, strings, workspace};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use codenomad_client::git::{Repository, Worktree, Worktrees};
use rune::{Key, Mods, Runtime};
use serde_json::json;
use std::time::{Duration, Instant};

fn worktree(slug: &str, directory: &str) -> Worktree {
    Worktree {
        slug: slug.into(),
        label: None,
        directory: directory.into(),
        service_directory: None,
        branch: Some(if slug == "root" { "main" } else { slug }.into()),
        head: None,
        missing: false,
    }
}

fn hidden_panel_worktree_state(http: &http::Http) -> State {
    let mut s = init();
    let mut backend = http.backend.clone();
    backend.session.clear();
    backend.session_directory = None;
    let project = Project {
        id: backend.workspace.clone(),
        path: "/repo".into(),
        temporary: false,
    };
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.project = Some(project.clone());
    launcher.connection = Some(backend.clone());
    launcher.server_id = Some("srv-local".into());
    s.screen = Screen::Launcher(Box::new(launcher));
    let mut ws = workspace::Ui::new();
    ws.fixture_ready();
    s.workspace = Some(ws);
    workspace::opened(&mut s, &project);
    crate::files::bind(&mut s, &backend);
    crate::git::connected_placed(&mut s, &backend, "wt-a");
    crate::git::fixture_inventory(
        &mut s,
        Worktrees {
            repository: Repository::Git,
            default_directory: None,
            non_removable: Default::default(),
            trees: vec![
                worktree("root", "/repo"),
                worktree("wt-a", "/repo/.codenomad/worktrees/wt-a"),
                worktree("wt-b", "/repo/.codenomad/worktrees/wt-b"),
            ],
        },
    );
    s.files.as_mut().unwrap().online(true);
    crate::git::show(&mut s, false);
    s
}

fn edit_palette_query(rt: &mut Runtime<State>, text: &str) {
    assert!(
        field_focused(rt),
        "palette search field must be focused before editing"
    );
    if !rt.state.command_palette.query.text.is_empty() {
        send_key(rt, Key::Command('a'), primary_mods(false));
    }
    if text.is_empty() {
        if !rt.state.command_palette.query.text.is_empty() {
            send_key(rt, Key::Backspace, Mods::default());
        }
    } else {
        rt.paste(text);
        settle(rt);
    }
    assert_eq!(rt.state.command_palette.query.text, text);
    assert!(
        field_focused(rt),
        "palette search field must stay focused after editing"
    );
}

fn field_focused(rt: &Runtime<State>) -> bool {
    rt.elements()
        .into_iter()
        .any(|el| el.focused && el.path.contains(FIELD))
}

async fn poll_until_settled(rt: &mut Runtime<State>) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let mut changed = false;
        rt.update(|s, tx| {
            changed = strings::with_locale("en", || poll(s, tx));
        });
        if changed || !rt.state.command_palette.files.is_pending() {
            break;
        }
        assert!(Instant::now() < deadline, "palette file search deadline");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

async fn accept(http: &http::Http) -> http::Request {
    http::wait(http.accept()).await
}

async fn drain_open_preview(
    rt: &mut Runtime<State>,
    http: &http::Http,
    directory: &str,
    path: &str,
    text: &str,
) {
    rt.state.files.as_mut().unwrap().poll(20.0);
    for _ in 0..2 {
        let preview_req = accept(http).await;
        if preview_req.header.contains("/instance/api/location") {
            preview_req
                .reply(
                    200,
                    json!({"data": {"directory": directory, "project": {"id": "p"}}}),
                )
                .await;
        } else {
            preview_req
                .preview(path, &STANDARD.encode(text), Some("v1"))
                .await;
        }
        rt.state.files.as_mut().unwrap().poll(20.0);
    }
}

#[test]
fn file_search_awaits_display_before_enter_and_opens_worktree_path_without_session() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(hidden_panel_worktree_state(&http));
        assert!(!rt.state.files.as_ref().unwrap().panel);
        assert_eq!(workspace::active_session(&rt.state), None);

        rt.update(open);
        settle(&mut rt);
        edit_palette_query(&mut rt, "sstrf");
        assert!(rt.state.command_palette.files.is_pending());

        // Enter pressed while search is pending stays inert with no replay.
        send_key(&mut rt, Key::Enter, Mods::default());
        assert!(palette_open(&rt.state));
        assert!(!crate::files::has_preview(&rt.state));

        let req = accept(&http).await;
        assert!(
            req.header
                .starts_with("GET /api/workspaces/owned/files/search?")
                && req
                    .header
                    .contains("directory=%2Frepo%2F.codenomad%2Fworktrees%2Fwt-a")
                && req.header.contains("q=sstrf")
                && req.header.contains("limit=100"),
            "unexpected request: {}",
            req.header
        );
        req.reply(
            200,
            json!([
                {"path": "crates/codenomad-client/src/session_transfer.rs", "type": "file"},
                {"path": "crates/codenomad-client/src", "type": "directory"},
                {"path": ".git/config", "type": "file"},
                {"path": "pkg\\bad.rs", "type": "file"},
                {"path": "README.md", "type": "file"}
            ]),
        )
        .await;

        poll_until_settled(&mut rt).await;
        // Before the Files group has rendered, initial empty selection stays inert on Enter.
        assert_eq!(rt.state.command_palette.selected_file_path(), None);
        rt.update(|s, tx| {
            assert!(!strings::with_locale("en", || super::execute_selected(
                s, tx
            )));
        });
        assert!(palette_open(&rt.state));

        // After display, the mount probe promotes the first entry in server order without moving focus.
        settle(&mut rt);
        assert!(field_focused(&rt));
        let entries = strings::with_locale("en", || visible_entries(&rt.state));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].group, Group::Files);
        assert_eq!(entries[0].label.as_ref(), "session_transfer.rs");
        assert_eq!(
            entries[0].description.as_deref(),
            Some("crates/codenomad-client/src")
        );
        assert_eq!(entries[1].label.as_ref(), "README.md");
        assert_eq!(entries[1].description.as_deref(), None);
        assert_eq!(
            rt.state.command_palette.selected_file_path(),
            Some("crates/codenomad-client/src/session_transfer.rs")
        );
        let first_key = match &entries[0].id {
            EntryId::File(file) => file_item_key(file),
            other => panic!("expected file entry, got {other:?}"),
        };
        assert_eq!(
            search_active_descendant(&rt).as_deref(),
            Some(first_key.as_str())
        );

        // Explicit Enter opens the file on the selected worktree without creating a session.
        send_key(&mut rt, Key::Enter, Mods::default());
        assert!(!palette_open(&rt.state));
        assert!(crate::files::has_preview(&rt.state));
        assert!(rt.state.screen.is_launcher());
        assert_eq!(workspace::active_session(&rt.state), None);
        assert!(!rt.state.files.as_ref().unwrap().panel);
        let target = rt
            .state
            .files
            .as_ref()
            .unwrap()
            .reader
            .target()
            .expect("opened reader target");
        assert_eq!(target.directory, "/repo/.codenomad/worktrees/wt-a");
        assert_eq!(
            target.path,
            "crates/codenomad-client/src/session_transfer.rs"
        );

        drain_open_preview(
            &mut rt,
            &http,
            "/repo/.codenomad/worktrees/wt-a",
            "crates/codenomad-client/src/session_transfer.rs",
            "pub fn transfer() {}\n",
        )
        .await;
        http.quiet().await;
    });
}

#[test]
fn stale_file_selection_and_click_stay_inert_across_checkout_switch() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(hidden_panel_worktree_state(&http));

        rt.update(open);
        settle(&mut rt);
        edit_palette_query(&mut rt, "quux");

        let req_a = accept(&http).await;
        assert!(
            req_a
                .header
                .contains("directory=%2Frepo%2F.codenomad%2Fworktrees%2Fwt-a")
                && req_a.header.contains("q=quux"),
            "{}",
            req_a.header
        );
        req_a
            .reply(200, json!([{"path": "quux.rs", "type": "file"}]))
            .await;
        poll_until_settled(&mut rt).await;
        settle(&mut rt);
        assert!(field_focused(&rt));

        let entries_a = strings::with_locale("en", || visible_entries(&rt.state));
        assert_eq!(entries_a.len(), 1);
        let id_a = entries_a[0].id.clone();
        assert_eq!(
            rt.state.command_palette.selected_file_path(),
            Some("quux.rs")
        );

        // Switch Workspace checkout from wt-a to wt-b without editing the query.
        rt.update(|s, tx| {
            let mut b = http.backend.clone();
            b.session.clear();
            b.session_directory = None;
            s.git.owner = None;
            crate::git::connected_placed(s, &b, "wt-b");
            crate::git::fixture_inventory(
                s,
                Worktrees {
                    repository: Repository::Git,
                    default_directory: None,
                    non_removable: Default::default(),
                    trees: vec![
                        worktree("root", "/repo"),
                        worktree("wt-a", "/repo/.codenomad/worktrees/wt-a"),
                        worktree("wt-b", "/repo/.codenomad/worktrees/wt-b"),
                    ],
                },
            );
            crate::git::show(s, false);
            let _ = strings::with_locale("en", || poll(s, tx));
        });
        assert!(rt.state.command_palette.files.is_pending());

        let req_b = accept(&http).await;
        assert!(
            req_b
                .header
                .contains("directory=%2Frepo%2F.codenomad%2Fworktrees%2Fwt-b")
                && req_b.header.contains("q=quux"),
            "{}",
            req_b.header
        );
        req_b
            .reply(200, json!([{"path": "quux.rs", "type": "file"}]))
            .await;
        poll_until_settled(&mut rt).await;
        settle(&mut rt);
        assert!(field_focused(&rt));

        let entries_b = strings::with_locale("en", || visible_entries(&rt.state));
        assert_eq!(entries_b.len(), 1);
        assert_ne!(entries_b[0].id, id_a);
        assert_eq!(search_active_descendant(&rt), None);

        // Neither Enter on the old pinned selection nor a stale click from wt-a can open wt-b.
        send_key(&mut rt, Key::Enter, Mods::default());
        assert!(palette_open(&rt.state));
        assert!(!crate::files::has_preview(&rt.state));
        rt.update(|s, tx| {
            assert!(!strings::with_locale("en", || super::execute_by_entry(
                s, &id_a, tx
            )));
        });
        assert!(palette_open(&rt.state));
        assert!(!crate::files::has_preview(&rt.state));

        // The palette remains operational: explicit navigation selects and opens wt-b's quux.rs.
        send_key(&mut rt, Key::End, Mods::default());
        assert_eq!(
            search_active_descendant(&rt).as_deref(),
            Some(entries_b[0].row_key().as_str())
        );
        send_key(&mut rt, Key::Enter, Mods::default());
        assert!(!palette_open(&rt.state));
        let opened = rt
            .state
            .files
            .as_ref()
            .unwrap()
            .reader
            .target()
            .expect("opened wt-b target");
        assert_eq!(opened.directory, "/repo/.codenomad/worktrees/wt-b");
        assert_eq!(opened.path, "quux.rs");
        drain_open_preview(
            &mut rt,
            &http,
            "/repo/.codenomad/worktrees/wt-b",
            "quux.rs",
            "fn b() {}\n",
        )
        .await;
        http.quiet().await;
    });
}

#[test]
fn pinned_command_selection_stays_unchanged_when_files_arrive_at_end() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(hidden_panel_worktree_state(&http));

        rt.update(open);
        settle(&mut rt);
        edit_palette_query(&mut rt, "settings");
        let pinned_before = rt
            .state
            .command_palette
            .selected_command_id()
            .expect("pinned command");

        let req = accept(&http).await;
        assert!(req.header.contains("q=settings"), "{}", req.header);
        req.reply(200, json!([{"path": "src/settings.rs", "type": "file"}]))
            .await;
        poll_until_settled(&mut rt).await;
        settle(&mut rt);
        assert!(field_focused(&rt));

        let entries = strings::with_locale("en", || visible_entries(&rt.state));
        assert_eq!(entries.last().map(|e| e.group), Some(Group::Files));
        assert_eq!(
            rt.state.command_palette.selected_command_id(),
            Some(pinned_before)
        );

        // End navigates to the Files row at the bottom.
        send_key(&mut rt, Key::End, Mods::default());
        assert_eq!(
            rt.state.command_palette.selected_file_path(),
            Some("src/settings.rs")
        );
        http.quiet().await;
    });
}

#[test]
fn query_guards_debounce_invalidation_and_confirmation_refusal_restore_focus() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(hidden_panel_worktree_state(&http));
        let (wake, _) = http::wake_signal();
        rt.state.wake = wake;

        rt.update(open);
        settle(&mut rt);

        // Empty, dot, ./, trailing /, out-of-bounds, and IME preedit trigger zero reads.
        let oversized = "a".repeat(513);
        for skipped in ["", ".", "./", "./.", "src/", "./src/", oversized.as_str()] {
            edit_palette_query(&mut rt, skipped);
            assert!(
                !rt.state.command_palette.files.is_pending(),
                "must not schedule read for {skipped:?}"
            );
        }
        edit_palette_query(&mut rt, "");
        assert!(!rt.state.command_palette.files.is_pending());
        rt.ime(rune::edit::Ime::Preedit("sstrf".into(), None, Vec::new()));
        settle(&mut rt);
        assert!(rt.state.command_palette.query.is_composing());
        assert!(!rt.state.command_palette.files.is_pending());
        rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
        settle(&mut rt);
        assert!(!rt.state.command_palette.query.is_composing());
        assert!(field_focused(&rt));

        // Rapid edits cancel the first debounced request so only the latest query hits the server.
        rt.paste("sst");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.command_palette.query.text, "sst");
        assert!(rt.state.command_palette.files.is_pending());
        rt.paste("rf");
        settle(&mut rt);
        assert_eq!(rt.state.command_palette.query.text, "sstrf");
        assert!(field_focused(&rt));
        let req = accept(&http).await;
        assert!(
            req.header.contains("q=sstrf"),
            "expected debounced query: {}",
            req.header
        );

        // Auth loss while request is in flight discards the late response.
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().password_required = true;
        });
        req.reply(200, json!([{"path": "src/stale.rs", "type": "file"}]))
            .await;
        poll_until_settled(&mut rt).await;
        assert!(
            strings::with_locale("en", || visible_entries(&rt.state))
                .iter()
                .all(|e| e.group != Group::Files)
        );
        rt.update(|s, _| {
            s.screen.launcher_mut().unwrap().password_required = false;
        });
        rt.update(super::close);
        settle(&mut rt);

        // Open a dirty detached file with an active Discard confirmation, then attempt to open
        // another file from the palette: refusal closes palette, restores focus, and preserves state.
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            let target = crate::files::workspace_path_target(&rt.state).expect("target");
            rt.update(|s, tx| {
                assert!(crate::files::open_workspace_path(
                    s, &target, "first.rs", tx
                ));
            });
            drain_open_preview(&mut rt, &http, &target.directory, "first.rs", "alpha").await;
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                rt.update_if(|s, _| s.files.as_mut().unwrap().poll(20.0));
                if rt.state.files.as_ref().unwrap().document.editable() {
                    break;
                }
                assert!(Instant::now() < deadline);
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            rt.update(|s, _| {
                let ui = s.files.as_mut().unwrap();
                let scope = ui.document.scope();
                ui.document.input(scope).set_selection(0, 5);
                ui.document.input(scope).insert("dirty");
                ui.document.changed(scope);
                ui.refresh_document(scope);
                ui.fixture_set_detached(true);
            });
            let confirm = rt
                .state
                .files
                .as_ref()
                .unwrap()
                .document
                .confirmation()
                .expect("confirmation");

            rt.update(|_, tx| {
                tx.focus(rune_theme_codenomad::shell::command_palette::TRIGGER, true);
            });
            settle(&mut rt);
            rt.update(open);
            settle(&mut rt);
            edit_palette_query(&mut rt, "second");
            let req2 = accept(&http).await;
            assert!(req2.header.contains("q=second"), "{}", req2.header);
            req2.reply(200, json!([{"path": "second.rs", "type": "file"}]))
                .await;
            poll_until_settled(&mut rt).await;
            settle(&mut rt);
            assert!(field_focused(&rt));

            let second_id = strings::with_locale("en", || visible_entries(&rt.state))
                .into_iter()
                .find(|entry| entry.group == Group::Files)
                .expect("settled second.rs entry")
                .id;
            rt.update(|s, tx| {
                assert!(strings::with_locale("en", || super::execute_by_entry(
                    s, &second_id, tx
                )));
            });
            settle(&mut rt);
            assert!(!palette_open(&rt.state));
            let ui = rt.state.files.as_ref().unwrap();
            assert_eq!(ui.reader.target().unwrap().path, "first.rs");
            assert_eq!(ui.document.edit().text, "dirty");
            assert_eq!(ui.document.confirmation(), Some(confirm));
            assert!(ui.is_detached());
            assert!(rt.elements().into_iter().any(|el| {
                el.focused
                    && el.key.as_deref()
                        == Some(rune_theme_codenomad::shell::command_palette::TRIGGER)
            }));
        }
        http.quiet().await;
    });
}
