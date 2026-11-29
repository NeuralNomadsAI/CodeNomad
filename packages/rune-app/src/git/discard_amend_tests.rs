use super::*;
use crate::files::test_http::{Http, wait};
use codenomad_client::git::{Change, Commit, Section, Status};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::git_panel as theme;

fn modified(path: &str, staged: bool, unstaged: bool) -> Status {
    let delta = Change {
        kind: "modified".into(),
        additions: 3,
        deletions: 1,
    };
    Status {
        path: path.into(),
        original_path: None,
        whitespace_only: false,
        staged: staged.then(|| delta.clone()),
        unstaged: unstaged.then_some(delta),
    }
}

fn render_panel(s: &crate::State, cx: &mut rune::Cx<crate::State>) -> rune::El {
    crate::strings::with_locale("en", || {
        crate::settings::render(s, cx, |_| panel(s, 420.0, rune::el()))
    })
}

fn render_compact_panel(s: &crate::State, cx: &mut rune::Cx<crate::State>) -> rune::El {
    crate::strings::with_locale("en", || {
        crate::settings::render(s, cx, |_| panel(s, 260.0, rune::el()))
    })
}

fn settle(rt: &mut Runtime<crate::State>) {
    for _ in 0..4 {
        rt.update(|s, tx| {
            super::menu::poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<crate::State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn press_key(rt: &mut Runtime<crate::State>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    settle(rt);
}

fn find_node<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if node.get("key").and_then(|v| v.as_str()) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}

fn has_state(node: &serde_json::Value, flag: &str) -> bool {
    node.get("states")
        .and_then(|v| v.as_array())
        .is_some_and(|list| list.iter().any(|v| v.as_str() == Some(flag)))
}

fn make_state(
    backend: Backend,
    wake: Wake,
    head: Option<String>,
    rows: Vec<Status>,
    commits: Vec<Commit>,
) -> crate::State {
    let mut state = crate::init();
    let mut owner = Ui::new(backend, Some("D:/repo".into()), Reads::default(), wake);
    owner.online = true;
    owner.shown = true;
    owner.mode = Mode::Changes;
    owner.accept(
        Lane::Worktrees,
        Value::Worktrees(Worktrees {
            repository: Repository::Git,
            trees: vec![Worktree {
                slug: "root".into(),
                label: None,
                directory: "D:/repo".into(),
                service_directory: None,
                branch: Some("main".into()),
                head: head.clone(),
                missing: false,
            }],
        }),
    );
    owner.accept(
        Lane::Changes,
        Value::Changes(rows, None, owner.index_revision),
    );
    if !commits.is_empty() {
        owner.accept(
            Lane::History,
            Value::History(
                Page {
                    head,
                    commits,
                    has_more: false,
                },
                false,
            ),
        );
    }
    state.git.owner = Some(owner);
    state
}

fn dummy_backend() -> Backend {
    Backend {
        base: "http://127.0.0.1:1/".into(),
        workspace: "workspace".into(),
        session: "session".into(),
        client: codenomad_client::http::Http::new().unwrap(),
        client_id: "test".into(),
        session_directory: None,
        fresh_mode: false,
    }
}

#[test]
fn discard_requires_explicit_confirmation_cancel_and_enter_stay_safe() {
    let state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![modified("src/lib.rs", false, true)],
        vec![],
    );
    let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Clicking the inline discard icon opens the alertdialog without mutating.
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    assert!(overlay_open(&rt.state));
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .mutation
            .is_none()
    );
    let tree = rt.accessibility_json();
    let dialog = find_node(&tree, theme::DISCARD_DIALOG).expect("discard alertdialog");
    assert_eq!(dialog["role"], "alert-dialog");
    let cancel = find_node(&tree, theme::DISCARD_CANCEL).expect("discard cancel button");
    let confirm = find_node(&tree, theme::DISCARD_CONFIRM).expect("discard confirm button");
    for (name, node) in [
        (theme::DISCARD_DIALOG, dialog),
        (theme::DISCARD_CANCEL, cancel),
        (theme::DISCARD_CONFIRM, confirm),
    ] {
        let bounds = node["bounds"].as_array().expect("bounds");
        let x = bounds[0].as_f64().unwrap();
        let y = bounds[1].as_f64().unwrap();
        let w = bounds[2].as_f64().unwrap();
        let h = bounds[3].as_f64().unwrap();
        assert!(
            x >= 0.0 && y >= 0.0 && x + w <= 420.5 && y + h <= 640.5,
            "{name} must stay inside panel viewport bounds (got [{x}, {y}, {w}, {h}])"
        );
    }
    assert!(
        has_state(cancel, "focused"),
        "Cancel must receive initial focus so reflex Enter never discards"
    );

    // Pressing Enter while Cancel is focused dismisses safely without mutating.
    press_key(&mut rt, Key::Enter);
    assert!(!overlay_open(&rt.state));
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .mutation
            .is_none()
    );

    // Re-open and cancel via Escape.
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    assert!(overlay_open(&rt.state));
    press_key(&mut rt, Key::Escape);
    assert!(!overlay_open(&rt.state));
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .mutation
            .is_none()
    );

    // Re-open and click Cancel button explicitly.
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    click(&mut rt, theme::DISCARD_CANCEL);
    assert!(!overlay_open(&rt.state));
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .mutation
            .is_none()
    );
}

#[test]
fn discard_confirm_sends_wire_payload_for_unstaged_and_staged_and_refreshes() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = codenomad_client::bounded(4);
        let wake: Wake = std::sync::Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let state = make_state(
            http.backend.clone(),
            wake,
            Some("a".repeat(40)),
            vec![
                modified("src/lib.rs", false, true),
                modified("src/staged.rs", true, false),
            ],
            vec![],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        settle(&mut rt);

        // Open a local preview on src/lib.rs to verify discard dirties Preview too.
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            owner.replace_preview(Preview {
                source: Source::Local(Section::Unstaged),
                path: "src/lib.rs".into(),
                original_path: None,
            });
        });
        settle(&mut rt);
        assert!(has_preview(&rt.state));

        // Unstaged discard: confirm sends {"paths":["src/lib.rs"],"staged":false}.
        click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
        click(&mut rt, theme::DISCARD_CONFIRM);
        assert!(!overlay_open(&rt.state));

        let req = http.accept().await;
        assert!(
            req.header.starts_with("POST ") && req.header.contains("/git-discard HTTP/"),
            "expected POST git-discard, got {}",
            req.header
        );
        assert_eq!(
            req.body,
            serde_json::json!({"paths": ["src/lib.rs"], "staged": false})
        );
        req.reply(200, serde_json::json!({"ok": true})).await;
        wait(wake_rx.recv()).await.unwrap();

        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert!(owner.requests.mutation.is_none());
            assert!(owner.mutation_message.is_none());
            assert!(owner.take_files_invalidation());
            assert!(owner.requests.slot(Lane::Changes).dirty);
            assert!(owner.requests.slot(Lane::History).dirty);
            assert!(owner.requests.slot(Lane::Preview).dirty);

            // Re-sync changes so can_change_index() is green, then discard staged file.
            owner.requests.slot_mut(Lane::Changes).dirty = false;
            owner.accept(
                Lane::Changes,
                Value::Changes(
                    vec![modified("src/staged.rs", true, false)],
                    None,
                    owner.index_revision,
                ),
            );
        });
        settle(&mut rt);

        click(&mut rt, "git-row-staged:discard:src/staged.rs");
        click(&mut rt, theme::DISCARD_CONFIRM);

        let req = http.accept().await;
        assert!(req.header.contains("/git-discard HTTP/"));
        assert_eq!(
            req.body,
            serde_json::json!({"paths": ["src/staged.rs"], "staged": true})
        );
        req.reply(200, serde_json::json!({"ok": true})).await;
        wait(wake_rx.recv()).await.unwrap();
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert!(owner.mutation_message.is_none());
        });
    });
}

#[test]
fn bulk_discard_confirms_all_selected_paths_in_one_request() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = codenomad_client::bounded(4);
        let wake: Wake = std::sync::Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let state = make_state(
            http.backend.clone(),
            wake,
            Some("a".repeat(40)),
            vec![
                modified("a.rs", false, true),
                modified("b.rs", false, true),
                modified("c.rs", false, true),
            ],
            vec![],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        settle(&mut rt);

        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            owner.changes.select(
                Id {
                    section: Section::Unstaged,
                    path: "a.rs".into(),
                },
                false,
                false,
            );
            owner.changes.select(
                Id {
                    section: Section::Unstaged,
                    path: "c.rs".into(),
                },
                false,
                true,
            );
        });
        settle(&mut rt);

        click(&mut rt, "git-bulk-discard-unstaged");
        assert_eq!(
            rt.state
                .git
                .owner
                .as_ref()
                .unwrap()
                .pending_discard
                .as_ref()
                .map(|p| p.paths.clone()),
            Some(vec!["a.rs".into(), "b.rs".into(), "c.rs".into()])
        );
        click(&mut rt, theme::DISCARD_CONFIRM);

        let req = http.accept().await;
        assert_eq!(
            req.body,
            serde_json::json!({"paths": ["a.rs", "b.rs", "c.rs"], "staged": false})
        );
        req.reply(200, serde_json::json!({"ok": true})).await;
        wait(wake_rx.recv()).await.unwrap();

        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert!(owner.changes.bulk.is_empty());
        });
    });
}

#[test]
fn discard_fails_closed_on_404_and_preserves_server_400_refusal() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = codenomad_client::bounded(4);
        let wake: Wake = std::sync::Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let state = make_state(
            http.backend.clone(),
            wake,
            Some("a".repeat(40)),
            vec![modified("src/lib.rs", false, true)],
            vec![],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        settle(&mut rt);

        // 404 fail-closed -> localized unsupported message.
        click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
        click(&mut rt, theme::DISCARD_CONFIRM);
        let req = http.accept().await;
        req.reply(404, serde_json::json!({"error": "Not Found"}))
            .await;
        wait(wake_rx.recv()).await.unwrap();
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert_eq!(
                owner.mutation_message,
                Some((false, GitMessage::Key("integrations.line.unsupported")))
            );
            owner.requests.slot_mut(Lane::Changes).dirty = false;
            owner.accept(
                Lane::Changes,
                Value::Changes(
                    vec![modified("src/lib.rs", false, true)],
                    None,
                    owner.index_revision,
                ),
            );
        });
        settle(&mut rt);
        let tree = rt.accessibility_json();
        let alert = find_node(&tree, "git-mutation-message").expect("alert message");
        assert_eq!(alert["role"], "alert");

        // 400 conflict refusal -> preserves exact server error message.
        click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
        click(&mut rt, theme::DISCARD_CONFIRM);
        let req = http.accept().await;
        req.reply(
            400,
            serde_json::json!({"error": "Cannot discard conflicted path"}),
        )
        .await;
        wait(wake_rx.recv()).await.unwrap();
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert_eq!(
                owner.mutation_message,
                Some((
                    false,
                    GitMessage::Raw("Cannot discard conflicted path".into())
                ))
            );
        });
    });
}

#[test]
fn compact_overflow_menu_exposes_discard_and_opens_cancel_focused_dialog() {
    let long_path = "packages/rune-app/src/git/very_long_filename_for_overflow.rs";
    let state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![modified(long_path, false, true)],
        vec![],
    );
    let mut rt = Runtime::new(
        state,
        render_compact_panel,
        (260.0, 640.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);

    let trigger = format!("git-row-unstaged:menu:{long_path}:trigger");
    let discard_item = format!("git-row-unstaged:menu:{long_path}:item:discard");
    click(&mut rt, &trigger);
    let tree = rt.accessibility_json();
    assert!(find_node(&tree, &discard_item).is_some());

    click(&mut rt, &discard_item);
    let tree = rt.accessibility_json();
    assert!(find_node(&tree, theme::DISCARD_DIALOG).is_some());
    let cancel = find_node(&tree, theme::DISCARD_CANCEL).expect("discard cancel button");
    assert!(has_state(cancel, "focused"));
}

#[test]
fn amend_toggle_prefills_latest_commit_preserves_custom_draft_and_disables_on_unborn_repo() {
    let head = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_owned();
    let state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some(head.clone()),
        vec![modified("src/lib.rs", false, true)],
        vec![Commit {
            id: head,
            subject: "feat: initial commit".into(),
            author: "Dev".into(),
            date: "2026-11-29T00:00:00Z".into(),
            refs: "HEAD -> main".into(),
        }],
    );
    let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Without staged files and amend OFF, commit is disabled.
    assert!(!rt.state.git.owner.as_ref().unwrap().can_commit());

    // Toggling Amend ON pre-fills the last commit subject and enables commit without staged files.
    click(&mut rt, "git-commit-amend");
    let owner = rt.state.git.owner.as_ref().unwrap();
    assert!(owner.changes.amend);
    assert_eq!(owner.changes.draft.text, "feat: initial commit");
    assert!(owner.can_commit());
    let tree = rt.accessibility_json();
    let checkbox = find_node(&tree, "git-commit-amend").expect("amend checkbox");
    assert_eq!(checkbox["role"], "check-box");
    assert!(has_state(checkbox, "checked"));
    let submit = find_node(&tree, "git-commit").expect("commit button");
    assert!(!has_state(submit, "disabled"));

    // Turning Amend OFF and typing a custom message preserves the custom message when re-enabling.
    click(&mut rt, "git-commit-amend");
    rt.update(|s, _| {
        s.git.owner.as_mut().unwrap().changes.draft = TextEdit::new("fix: keep my draft");
    });
    settle(&mut rt);
    click(&mut rt, "git-commit-amend");
    assert_eq!(
        rt.state.git.owner.as_ref().unwrap().changes.draft.text,
        "fix: keep my draft"
    );

    // Unborn repository (head: None, no commits): amend checkbox is disabled and cannot activate.
    let unborn = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        None,
        vec![modified("src/lib.rs", false, true)],
        vec![],
    );
    let mut rt = Runtime::new(unborn, render_panel, (420.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let checkbox = find_node(&tree, "git-commit-amend").expect("amend checkbox");
    assert!(has_state(checkbox, "disabled"));
    assert!(!rt.state.git.owner.as_ref().unwrap().can_amend());
}

#[test]
fn amend_submit_uses_dedicated_route_and_fails_closed_on_404() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = codenomad_client::bounded(4);
        let wake: Wake = std::sync::Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let head = "a".repeat(40);
        let state = make_state(
            http.backend.clone(),
            wake,
            Some(head.clone()),
            vec![],
            vec![Commit {
                id: head,
                subject: "old subject".into(),
                author: "Dev".into(),
                date: "2026-11-29T00:00:00Z".into(),
                refs: "HEAD -> main".into(),
            }],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        settle(&mut rt);

        click(&mut rt, "git-commit-amend");
        rt.update(|s, _| {
            s.git.owner.as_mut().unwrap().changes.draft = TextEdit::new("reworded commit");
        });
        settle(&mut rt);
        click(&mut rt, "git-commit");

        // 404 fail-closed: hits /git-commit-amend (never /git-commit), preserves draft & amend state.
        let req = http.accept().await;
        assert!(
            req.header.starts_with("POST ") && req.header.contains("/git-commit-amend HTTP/"),
            "expected POST git-commit-amend, got {}",
            req.header
        );
        assert_eq!(req.body, serde_json::json!({"message": "reworded commit"}));
        req.reply(404, serde_json::json!({"error": "Not Found"}))
            .await;
        wait(wake_rx.recv()).await.unwrap();
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert_eq!(
                owner.mutation_message,
                Some((false, GitMessage::Key("integrations.line.unsupported")))
            );
            assert!(owner.changes.amend);
            assert_eq!(owner.changes.draft.text, "reworded commit");
            owner.requests.slot_mut(Lane::Changes).dirty = false;
            owner.accept(
                Lane::Changes,
                Value::Changes(vec![], None, owner.index_revision),
            );
        });
        settle(&mut rt);

        // 200 OK: resets amend flag, clears draft, marks Worktrees + Changes + History dirty.
        click(&mut rt, "git-commit");
        let req = http.accept().await;
        assert!(req.header.contains("/git-commit-amend HTTP/"));
        req.reply(
            200,
            serde_json::json!({"ok": true, "commitSha": "b".repeat(40)}),
        )
        .await;
        wait(wake_rx.recv()).await.unwrap();
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert!(!owner.changes.amend);
            assert!(owner.changes.draft.text.is_empty());
            assert_eq!(
                owner.mutation_message,
                Some((
                    true,
                    GitMessage::Key("instanceShell.gitChanges.commit.success")
                ))
            );
            assert!(owner.take_files_invalidation());
            assert!(owner.requests.slot(Lane::Worktrees).dirty);
            assert!(owner.requests.slot(Lane::Changes).dirty);
            assert!(owner.requests.slot(Lane::History).dirty);
        });
    });
}
