use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;

fn settle_shell(rt: &mut Runtime<State>) {
    for _ in 0..20 {
        rt.update(|s, tx| {
            crate::shell::sync(s);
            crate::files::poll(s, 20.0, tx);
        });
        rt.frame(0.025);
    }
}

fn press(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let ev = KeyEvent { key, mods };
    rt.key(ev.clone());
    rt.frame(0.02);
    rt.key_up(ev);
    rt.frame(0.02);
    rt.frame(0.02);
}

fn inner_search_input_focused(rt: &Runtime<State>) -> bool {
    rt.elements().into_iter().any(|el| {
        el.focused
            && el.path.contains("files-content-search-input")
            && el.key.as_deref() == Some("input")
    })
}

fn no_session_project_runtime(http: &http::Http) -> Runtime<State> {
    let mut state = crate::init();
    let mut project_backend = http.backend.clone();
    project_backend.session.clear();
    let project = crate::catalog::Project {
        id: project_backend.workspace.clone(),
        path: "/private".into(),
        temporary: false,
    };
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.project = Some(project.clone());
    launcher.sessions = vec![crate::catalog::Session {
        id: "ses_existing".into(),
        title: "Existing conversation".into(),
    }];
    state.screen = crate::Screen::Launcher(Box::new(launcher));
    let mut workspace = crate::workspace::Ui::new();
    workspace.fixture_ready();
    state.workspace = Some(workspace);
    crate::workspace::opened(&mut state, &project);
    crate::files::bind(&mut state, &project_backend);
    state.git.owner = Some(crate::git::Ui::new(
        project_backend,
        Some(project.path),
        state.reads.clone(),
        state.wake.clone(),
    ));
    let ui = state.files.as_mut().unwrap();
    ui.online(true);
    let entry = |name: &str, kind| Entry {
        path: name.into(),
        name: name.into(),
        kind,
        absolute_path: None,
        directory_identity: None,
        size: None,
        modified_at: None,
    };
    ui.tree.activate(true);
    let read = ui.tree.take_refresh().pop().unwrap();
    ui.tree.complete(
        read,
        Ok(vec![
            entry("src", EntryKind::Directory),
            entry("notes.txt", EntryKind::File),
        ]),
        Ok,
    );
    let mut rt = Runtime::new(state, english, (1400.0, 900.0), Env::new(false, 1.0));
    rt.on_key = Some(crate::shell::keys);
    settle_shell(&mut rt);
    click(&mut rt, "right-panel-tab-files");
    settle_shell(&mut rt);
    rt
}

async fn settle_content_search(rt: &mut Runtime<State>) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        rt.update_if(|state, _| state.files.as_mut().unwrap().poll(20.0));
        if !rt.state.files.as_ref().unwrap().content_search.busy() {
            break;
        }
        assert!(Instant::now() < deadline, "content search settle deadline");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    settle_shell(rt);
}

#[test]
fn workspace_content_search_works_without_session_opens_1_based_line_and_preserves_state() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = no_session_project_runtime(&http);
        rt.state.draft = rune::TextEdit::new("composer draft kept");

        assert!(rt.state.screen.is_launcher());
        assert_eq!(crate::workspace::active_session(&rt.state), None);
        assert!(rt.find("files-content-search-input").is_some());

        // Type literal Unicode query with significant space, toggle Match case, submit explicitly.
        click(&mut rt, "files-content-search-input");
        rt.paste("café ");
        rt.frame(0.02);
        click(&mut rt, "files-content-search-case");
        assert!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .content_search
                .case_sensitive
        );
        http.quiet().await;

        click(&mut rt, "files-content-search-submit");
        rt.frame(0.02);
        assert!(rt.state.files.as_ref().unwrap().content_search.busy());
        assert!(rt.find("files-content-search-loading").is_some());
        assert!(rt.find("files-content-search-cancel").is_some());
        assert!(
            rt.find("workspace-tree").is_none(),
            "hidden file tree must not be constructed while results pane is shown"
        );

        let search_req = http.accept().await;
        assert!(
            search_req
                .header
                .starts_with("GET /api/workspaces/owned/files/content-search?"),
            "{}",
            search_req.header
        );
        assert!(search_req.header.contains("case_sensitive=true"));
        assert!(search_req.header.contains("limit=100"));
        search_req
            .reply(
                200,
                json!({
                    "items": [{
                        "path": "notes.txt",
                        "line": 3,
                        "text": "line3 café and café again",
                        "submatches": [
                            {"start": 6, "end": 12},
                            {"start": 16, "end": 22}
                        ]
                    }],
                    "truncated": true
                }),
            )
            .await;
        settle_content_search(&mut rt).await;

        // Counts lines (1 matching line), never occurrences (2 submatches), and displays truncation.
        let a11y = rt.accessibility_json();
        let count_node = accessible(&a11y, "files-content-search-count").expect("line count");
        assert_eq!(count_node["name"].as_str(), Some("1 matching line"));
        assert!(accessible(&a11y, "files-content-search-truncated").is_some());

        // Click result -> opens source reader at 1-based line 3 without requiring a session.
        click(&mut rt, "files-content-search-result-0");
        rt.state.files.as_mut().unwrap().poll(20.0);
        let source_body = "line1\nline2\nline3 café and café again\nline4\n";
        let mut saw_preview = false;
        let mut saw_location = false;
        for _ in 0..2 {
            let req = http.accept().await;
            if req.header.contains("/instance/api/location") {
                saw_location = true;
                req.reply(
                    200,
                    json!({
                        "data": {
                            "directory": "/private",
                            "project": {"id": "project-native"}
                        }
                    }),
                )
                .await;
            } else {
                saw_preview = true;
                assert!(req.header.contains("path=notes.txt"), "{}", req.header);
                req.preview("notes.txt", &STANDARD.encode(source_body), Some("v1"))
                    .await;
            }
            rt.state.files.as_mut().unwrap().poll(20.0);
        }
        assert!(saw_preview && saw_location);
        settle(&mut rt).await;
        settle_shell(&mut rt);

        assert!(crate::files::has_preview(&rt.state));
        let ui = rt.state.files.as_ref().unwrap();
        assert!(ui.presentation.source);
        // Line 3 starts at byte offset len("line1\nline2\n") == 12.
        assert_eq!(ui.document.edit().anchor, 12);
        assert_eq!(ui.document.edit().focus, 12);

        // Make an unsaved file edit, then close reader and verify drafts, file list & results survive.
        rt.update(|s, _| {
            let ui = s.files.as_mut().unwrap();
            let scope = ui.document.scope();
            let updated = format!("{}unsaved edit\n", ui.document.edit().text);
            ui.document.input(scope).replace_text(&updated);
            ui.document.changed(scope);
        });
        assert!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .document
                .has_unsaved_edits()
        );
        click(&mut rt, "file-close");
        settle_shell(&mut rt);

        assert!(!crate::files::has_preview(&rt.state));
        assert_eq!(rt.state.draft.text, "composer draft kept");
        let tab = rt.state.workspace.as_ref().unwrap().active_key();
        assert!(rt.state.documents.has_tab_edits(tab));
        let ui = rt.state.files.as_ref().unwrap();
        assert_eq!(
            ui.rows.len(),
            2,
            "workspace file tree rows must stay preserved"
        );
        assert_eq!(ui.content_search.query.text, "café ");
        assert_eq!(
            ui.content_search.result().map(|r| r.items.len()),
            Some(1),
            "search results must stay preserved after closing reader"
        );
        assert!(rt.find("files-content-search-result-0").is_some());

        // Returning to the file tree keeps saved results reachable via Show results.
        rt.update(|_, tx| tx.focus("files-content-search-back", true));
        settle_shell(&mut rt);
        press(&mut rt, Key::Enter, Mods::default());
        settle_shell(&mut rt);
        assert!(inner_search_input_focused(&rt));
        assert!(rt.find("workspace-tree").is_some());
        assert!(rt.find("files-content-search-show-results").is_some());
        rt.update(|_, tx| tx.focus("files-content-search-show-results", true));
        settle_shell(&mut rt);
        press(&mut rt, Key::Enter, Mods::default());
        settle_shell(&mut rt);
        assert!(inner_search_input_focused(&rt));
        assert!(rt.find("files-content-search-result-0").is_some());
    });
}

#[test]
fn focus_targets_inner_kit_input_and_editing_or_case_toggle_invalidates_stale_results() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = no_session_project_runtime(&http);

        click(&mut rt, "files-content-search-input");
        rt.paste("alpha");
        rt.frame(0.02);
        press(&mut rt, Key::Enter, Mods::default());
        rt.frame(0.02);
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "items": [{
                        "path": "notes.txt",
                        "line": 1,
                        "text": "alpha line",
                        "submatches": [{"start": 0, "end": 5}]
                    }],
                    "truncated": false
                }),
            )
            .await;
        settle_content_search(&mut rt).await;

        // Down from input moves to result 0; Up and Escape return focus to the inner Kit input.
        click(&mut rt, "files-content-search-input");
        assert!(inner_search_input_focused(&rt));
        press(&mut rt, Key::Down, Mods::default());
        assert!(
            rt.elements()
                .into_iter()
                .any(|el| el.focused && el.key.as_deref() == Some("files-content-search-result-0"))
        );
        press(&mut rt, Key::Up, Mods::default());
        assert!(
            inner_search_input_focused(&rt),
            "Up from first result must focus the inner Kit text input"
        );

        press(&mut rt, Key::Down, Mods::default());
        press(&mut rt, Key::Escape, Mods::default());
        assert!(
            inner_search_input_focused(&rt),
            "Escape from result must focus the inner Kit text input"
        );

        // Editing the query invalidates old results without auto-searching and keeps input focused.
        rt.paste("2");
        rt.frame(0.02);
        settle_shell(&mut rt);
        assert!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .content_search
                .result()
                .is_none()
        );
        assert!(rt.find("files-content-search-result-0").is_none());
        assert!(rt.find("workspace-tree").is_some());
        http.quiet().await;

        // Re-search, then toggle Match case: stale results clear without auto-searching.
        press(&mut rt, Key::Enter, Mods::default());
        rt.frame(0.02);
        http.accept()
            .await
            .reply(
                200,
                json!({
                    "items": [{
                        "path": "notes.txt",
                        "line": 2,
                        "text": "alpha2 line",
                        "submatches": [{"start": 0, "end": 6}]
                    }],
                    "truncated": false
                }),
            )
            .await;
        settle_content_search(&mut rt).await;
        assert!(rt.find("files-content-search-result-0").is_some());

        click(&mut rt, "files-content-search-case");
        settle_shell(&mut rt);
        assert!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .content_search
                .result()
                .is_none()
        );
        assert!(rt.find("workspace-tree").is_some());
        http.quiet().await;

        // Clear button clears the query and returns focus directly to the inner Kit text input.
        click(&mut rt, "files-content-search-clear");
        settle_shell(&mut rt);
        assert!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .content_search
                .query
                .text
                .is_empty()
        );
        assert!(
            inner_search_input_focused(&rt),
            "Clear button must return focus to the inner Kit text input"
        );
    });
}

#[test]
fn long_content_search_results_stay_clickable_at_bottom_after_end() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = no_session_project_runtime(&http);
        click(&mut rt, "files-content-search-input");
        rt.paste("alpha");
        rt.frame(0.02);
        press(&mut rt, Key::Enter, Mods::default());
        rt.frame(0.02);
        let items: Vec<_> = (0..40)
            .map(|i| {
                json!({
                    "path": format!("match-{i:02}.txt"),
                    "line": i + 1,
                    "text": format!("alpha line {i}"),
                    "submatches": [{"start": 0, "end": 5}]
                })
            })
            .collect();
        http.accept()
            .await
            .reply(200, json!({ "items": items, "truncated": false }))
            .await;
        settle_content_search(&mut rt).await;

        click(&mut rt, "files-content-search-input");
        press(&mut rt, Key::Down, Mods::default());
        press(&mut rt, Key::End, Mods::default());
        settle_shell(&mut rt);

        rt.click("files-content-search-result-39");
        assert_eq!(
            rt.state
                .files
                .as_ref()
                .unwrap()
                .reader
                .target()
                .map(|target| target.path.as_str()),
            Some("match-39.txt"),
            "clicking the last search result after End must open match-39.txt"
        );
    });
}

#[test]
fn workspace_content_search_cancel_unavailable_and_ctrl_f_independence() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut ui = http.ui(Store::default(), "content-search-ui");
        ui.panel = true;
        let entry = Entry {
            name: "main.rs".into(),
            path: "main.rs".into(),
            kind: EntryKind::File,
            absolute_path: None,
            directory_identity: None,
            size: None,
            modified_at: None,
        };
        ui.tree.activate(true);
        let read = ui.tree.take_refresh().pop().unwrap();
        ui.tree.complete(read, Ok(vec![entry]), Ok);
        let mut rt = shell_runtime(ui);

        // Start a search and click Cancel while pending.
        click(&mut rt, "files-content-search-input");
        rt.paste("alpha");
        rt.frame(0.02);
        press(&mut rt, Key::Enter, Mods::default());
        rt.frame(0.02);
        assert!(rt.state.files.as_ref().unwrap().content_search.busy());
        let pending_req = http.accept().await;

        click(&mut rt, "files-content-search-cancel");
        settle_shell(&mut rt);
        assert!(!rt.state.files.as_ref().unwrap().content_search.busy());
        assert_eq!(
            rt.state.files.as_ref().unwrap().content_search.query.text,
            "alpha"
        );
        pending_req.disconnected().await;

        // Absent capability (404) renders typed alert with no fallback requests.
        click(&mut rt, "files-content-search-submit");
        rt.frame(0.02);
        let unavailable_req = http.accept().await;
        unavailable_req
            .reply(404, json!({"error": "Not Found"}))
            .await;
        settle_content_search(&mut rt).await;
        let a11y = rt.accessibility_json();
        let err = accessible(&a11y, "files-content-search-error").expect("error alert");
        assert_eq!(err["role"].as_str(), Some("alert"));
        assert_eq!(err["name"].as_str(), Some("Text search is unavailable."));
        http.quiet().await;

        rt.update(|_, tx| tx.focus("files-content-search-retry", true));
        settle_shell(&mut rt);
        press(&mut rt, Key::Enter, Mods::default());
        assert!(inner_search_input_focused(&rt));
        let retry = http.accept().await;
        press(&mut rt, Key::Escape, Mods::default());
        retry.disconnected().await;
        assert!(!rt.state.files.as_ref().unwrap().content_search.busy());

        // Opening a file and using Ctrl+F in-file search stays independent of Workspace content search.
        open(
            &mut rt,
            &http,
            "main.rs",
            &STANDARD.encode("alpha one\nalpha two\n"),
        )
        .await;
        rt.update(|s, tx| {
            let ui = s.files.as_mut().unwrap();
            ui.presentation
                .search
                .open(&ui.document.edit().text, ui.document.revision(), tx);
            ui.presentation.search.query = rune::TextEdit::new("two");
            ui.presentation
                .search
                .on_query_changed(&ui.document.edit().text, ui.document.revision());
        });
        rt.frame(0.02);
        assert!(rt.state.files.as_ref().unwrap().presentation.search.open);
        assert_eq!(
            rt.state.files.as_ref().unwrap().presentation.search.count(),
            1
        );
        assert_eq!(
            rt.state.files.as_ref().unwrap().content_search.query.text,
            "alpha"
        );
    });
}
