use super::*;
use crate::files::test_http::{Http, wait};
use codenomad_client::git::{Change, Commit, Section, Status};
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use rune_theme_codenomad::git_panel as theme;

pub(super) fn modified(path: &str, staged: bool, unstaged: bool) -> Status {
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

fn untracked(path: &str) -> Status {
    Status {
        path: path.into(),
        original_path: None,
        whitespace_only: false,
        staged: None,
        unstaged: Some(Change {
            kind: "untracked".into(),
            additions: 5,
            deletions: 0,
        }),
    }
}

fn renamed(old_path: &str, new_path: &str) -> Status {
    Status {
        path: new_path.into(),
        original_path: Some(old_path.into()),
        whitespace_only: false,
        staged: Some(Change {
            kind: "renamed".into(),
            additions: 1,
            deletions: 1,
        }),
        unstaged: None,
    }
}

fn added_staged(path: &str, also_unstaged: bool) -> Status {
    Status {
        path: path.into(),
        original_path: None,
        whitespace_only: false,
        staged: Some(Change {
            kind: "added".into(),
            additions: 4,
            deletions: 0,
        }),
        unstaged: also_unstaged.then(|| Change {
            kind: "modified".into(),
            additions: 1,
            deletions: 0,
        }),
    }
}

pub(super) fn render_panel(s: &crate::State, cx: &mut rune::Cx<crate::State>) -> rune::El {
    crate::strings::with_locale("en", || {
        crate::settings::render(s, cx, |_| {
            rune_theme_codenomad::layout::with_overlays(
                panel(s, 420.0, rune::el()),
                discard_overlay(s).into_iter().collect(),
            )
        })
    })
}

fn render_compact_panel(s: &crate::State, cx: &mut rune::Cx<crate::State>) -> rune::El {
    crate::strings::with_locale("en", || {
        crate::settings::render(s, cx, |_| {
            rune_theme_codenomad::layout::with_overlays(
                panel(s, 260.0, rune::el()),
                discard_overlay(s).into_iter().collect(),
            )
        })
    })
}

pub(super) fn settle(rt: &mut Runtime<crate::State>) {
    for _ in 0..4 {
        rt.update(|s, tx| {
            super::menu::poll(s, tx);
        });
        rt.frame(1.0 / 60.0);
    }
}

pub(super) fn click(rt: &mut Runtime<crate::State>, key: &str) {
    if let Some((prefix, path)) = key.split_once(":discard:") {
        let trigger = format!("{prefix}:menu:{path}:trigger");
        let (tx, ty) = rt
            .find(&trigger)
            .unwrap_or_else(|| panic!("missing menu trigger {trigger}"));
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        settle(rt);
        let item = format!("{prefix}:menu:{path}:item:discard");
        let (ix, iy) = rt
            .find(&item)
            .unwrap_or_else(|| panic!("missing menu discard item {item}"));
        rt.pointer_down(ix, iy);
        rt.pointer_up(ix, iy);
        settle(rt);
        return;
    }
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

pub(super) fn find_node<'a>(
    node: &'a serde_json::Value,
    key: &str,
) -> Option<&'a serde_json::Value> {
    if node.get("key").and_then(|v| v.as_str()) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}

fn collect_text(node: &serde_json::Value, out: &mut Vec<String>) {
    for field in ["name", "label", "value"] {
        if let Some(s) = node.get(field).and_then(|v| v.as_str())
            && !s.is_empty()
        {
            out.push(s.to_owned());
        }
    }
    if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        for child in children {
            collect_text(child, out);
        }
    }
}

pub(super) fn has_state(node: &serde_json::Value, flag: &str) -> bool {
    node.get("states")
        .and_then(|v| v.as_array())
        .is_some_and(|list| list.iter().any(|v| v.as_str() == Some(flag)))
}

pub(super) fn make_state(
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
            default_directory: None,
            non_removable: Default::default(),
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

pub(super) fn dummy_backend() -> Backend {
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
fn git_ui_truncated_status_cannot_authorize_a_whole_index_commit() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake, ready) = codenomad_client::bounded(1);
        let mut state = make_state(
            http.backend.clone(),
            std::sync::Arc::new(move || {
                let _ = wake.try_send(());
            }),
            Some("a".repeat(40)),
            vec![modified("previous.rs", true, false)],
            vec![],
        );
        let ui = state.git.owner.as_mut().unwrap();
        ui.changes.draft = TextEdit::new("include a");
        assert!(ui.can_commit());
        ui.invalidate_index();
        ui.demand();
        let request = http.accept().await;
        assert!(request.header.contains("/git-status"));
        let body = br#"[{"path":"a.rs","stagedStatus":"modified","stagedAdditions":1,"stagedDeletions":0}]"#;
        request
            .send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     x-codenomad-git-status-truncated: 1\r\nx-codenomad-git-status-limit: 1\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                ),
                body,
            )
            .await;
        wait(ready.recv()).await.unwrap();
        assert!(ui.poll_results());
        assert!(!ui.can_commit(), "the index may also contain omitted files");
        assert_eq!(
            ui.changes.section(Section::Staged).next().unwrap().id.path,
            "a.rs"
        );
        assert!(!ui.can_change_index());

        ui.invalidate_index();
        ui.demand();
        assert!(!ui.can_change_index());
        http.accept()
            .await
            .reply(200, serde_json::from_slice(body).unwrap())
            .await;
        wait(ready.recv()).await.unwrap();
        assert!(ui.poll_results());
        assert!(ui.can_commit(), "the same rows now cover the whole index");
    });
}

#[test]
fn git_ui_discard_reopened_after_an_unstage_hint_waits_for_the_deletion_warning() {
    let path = "new.txt";
    let mut state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![added_staged(path, true)],
        vec![],
    );
    let ui = state.git.owner.as_mut().unwrap();
    let id = Id {
        section: Section::Unstaged,
        path: path.into(),
    };
    ui.request_discard(&id, None);
    assert!(ui.pending_discard_valid());
    assert!(ui.pending_discard.as_ref().unwrap().deleted.is_empty());

    // Another occurrence unstaged the addition. The same row now means delete.
    ui.event(&codenomad_client::transport::WorkspaceEvent::FilesChanged {
        workspace_id: ui.backend.workspace.clone(),
        changes: vec![codenomad_client::transport::DirectoryChange {
            directory: ui.tree().unwrap().directory.clone(),
            path: ".".into(),
        }],
    });
    ui.request_discard(&id, None);
    assert!(
        !ui.pending_discard_valid(),
        "the old warning only covers edits"
    );
    // An older read finishes as the trailing refresh becomes due.
    ui.requests.deliver_read(
        Lane::Changes,
        Ok(Value::Changes(
            vec![added_staged(path, true)],
            None,
            ui.index_revision,
        )),
    );
    ui.panel_reads_deferred = true;
    ui.poll(6.0);
    ui.request_discard(&id, None);
    assert!(!ui.pending_discard_valid());
    ui.requests.deliver_read(
        Lane::Changes,
        Ok(Value::Changes(
            vec![untracked(path)],
            None,
            ui.index_revision,
        )),
    );
    ui.request_discard(&id, None);
    assert!(!ui.pending_discard_valid());
    assert!(ui.poll_results());
    ui.request_discard(&id, None);
    assert!(ui.pending_discard_valid());
    assert!(ui.pending_discard.as_ref().unwrap().deleted.contains(path));
}

#[test]
fn staged_discard_warns_about_hidden_unstaged_edits_and_rechecks_the_scope() {
    let path = "sample.txt";
    let mut state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![modified(path, true, false)],
        vec![],
    );
    let ui = state.git.owner.as_mut().unwrap();
    let id = Id {
        section: Section::Staged,
        path: path.into(),
    };
    ui.request_discard(&id, None);
    assert!(
        ui.pending_discard
            .as_ref()
            .unwrap()
            .also_unstaged
            .is_empty()
    );

    let mut reindented = modified(path, true, true);
    reindented.whitespace_only = true;
    ui.accept(
        Lane::Changes,
        Value::Changes(vec![reindented], None, ui.index_revision),
    );
    assert!(
        ui.pending_discard.is_none(),
        "the old warning no longer covers the edit"
    );
    assert_eq!(ui.changes.section(Section::Unstaged).count(), 0);
    ui.request_discard(&id, None);
    assert!(
        ui.pending_discard
            .as_ref()
            .unwrap()
            .also_unstaged
            .contains(path)
    );
    ui.filesystem_hint();
    assert!(ui.pending_discard.is_none());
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
    let mut dialog_texts = Vec::new();
    collect_text(dialog, &mut dialog_texts);
    let joined = dialog_texts.join(" | ");
    assert!(
        joined.contains("Discard changes")
            && joined.contains("cannot be undone")
            && !joined.contains("Delete \""),
        "discard confirmation must use Discard copy and explicitly warn that the action is irreversible: {joined}"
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
fn staged_discard_with_unstaged_edits_untracked_and_rename_disclose_exact_scope() {
    let state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![
            modified("src/both.rs", true, true),
            untracked("src/new_file.rs"),
            added_staged("src/added_staged.rs", false),
            added_staged("src/added_and_edited.rs", true),
            renamed("src/old.rs", "src/new.rs"),
        ],
        vec![],
    );
    let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Discarding a staged file that also has unstaged edits explicitly discloses BOTH sections.
    click(&mut rt, "git-row-staged:discard:src/both.rs");
    let tree = rt.accessibility_json();
    let dialog = find_node(&tree, theme::DISCARD_DIALOG).expect("discard dialog");
    let mut texts = Vec::new();
    collect_text(dialog, &mut texts);
    let joined = texts.join(" | ");
    assert!(
        joined.contains("Staged Changes + Changes") || joined.contains("Staged + Changes"),
        "dual staged+unstaged discard must disclose both sections, got: {joined}"
    );
    assert!(
        joined.contains("src/both.rs"),
        "dialog must list target path: {joined}"
    );
    click(&mut rt, theme::DISCARD_CANCEL);

    // Untracked file discard explicitly labels deletion in the path list.
    click(&mut rt, "git-row-unstaged:discard:src/new_file.rs");
    let tree = rt.accessibility_json();
    let dialog = find_node(&tree, theme::DISCARD_DIALOG).expect("untracked discard dialog");
    let mut texts = Vec::new();
    collect_text(dialog, &mut texts);
    let joined = texts.join(" | ");
    assert!(
        joined.contains("src/new_file.rs · Delete"),
        "untracked file must explicitly indicate deletion, got: {joined}"
    );
    click(&mut rt, theme::DISCARD_CANCEL);

    // Staged added file (absent from HEAD -> server git rm -f) explicitly labels deletion.
    click(&mut rt, "git-row-staged:discard:src/added_staged.rs");
    let tree = rt.accessibility_json();
    let dialog = find_node(&tree, theme::DISCARD_DIALOG).expect("staged added discard dialog");
    let mut texts = Vec::new();
    collect_text(dialog, &mut texts);
    let joined = texts.join(" | ");
    assert!(
        joined.contains("src/added_staged.rs · Delete"),
        "staged added file must explicitly indicate deletion, got: {joined}"
    );
    click(&mut rt, theme::DISCARD_CANCEL);

    // Staged added file that also has unstaged edits shows BOTH combined scope and Delete tag.
    click(&mut rt, "git-row-staged:discard:src/added_and_edited.rs");
    let tree = rt.accessibility_json();
    let dialog = find_node(&tree, theme::DISCARD_DIALOG).expect("staged added+edited dialog");
    let mut texts = Vec::new();
    collect_text(dialog, &mut texts);
    let joined = texts.join(" | ");
    assert!(
        joined.contains("src/added_and_edited.rs · Staged Changes + Changes · Delete"),
        "staged added+edited file must disclose both dual scope and deletion, got: {joined}"
    );
    click(&mut rt, theme::DISCARD_CANCEL);

    // Rename row shows 1 changed file, keeps [old, new] wire paths, and labels ONLY new path for deletion.
    click(&mut rt, "git-row-staged:discard:src/new.rs");
    let pending = rt
        .state
        .git
        .owner
        .as_ref()
        .unwrap()
        .pending_discard
        .as_ref()
        .expect("pending rename discard");
    assert_eq!(pending.row_ids.len(), 1);
    assert_eq!(
        pending.paths,
        vec!["src/old.rs".to_owned(), "src/new.rs".to_owned()]
    );
    let tree = rt.accessibility_json();
    let dialog = find_node(&tree, theme::DISCARD_DIALOG).expect("rename discard dialog");
    let mut texts = Vec::new();
    collect_text(dialog, &mut texts);
    let joined = texts.join(" | ");
    assert!(
        joined.contains("1 changed file") && !joined.contains("2 changed files"),
        "rename dialog must display 1 changed file (not 2), got: {joined}"
    );
    assert!(
        joined.contains("src/new.rs · Delete") && !joined.contains("src/old.rs · Delete"),
        "staged rename must label only the new path for deletion, got: {joined}"
    );
}

#[test]
fn discard_modal_dismisses_on_lifecycle_transitions_and_stale_status() {
    let make_rt = || {
        let state = make_state(
            dummy_backend(),
            std::sync::Arc::new(|| {}),
            Some("a".repeat(40)),
            vec![modified("src/lib.rs", false, true)],
            vec![],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        settle(&mut rt);
        rt
    };

    // Mode change closes pending discard.
    let mut rt = make_rt();
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    assert!(overlay_open(&rt.state));
    rt.update(|s, _| s.git.owner.as_mut().unwrap().set_mode(Mode::History));
    settle(&mut rt);
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .is_none()
    );

    // dismiss_panel_overlays clears pending discard.
    let mut rt = make_rt();
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    assert!(overlay_open(&rt.state));
    rt.update(dismiss_panel_overlays);
    settle(&mut rt);
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .is_none()
    );

    // Going offline, hiding, deactivating, or detaching session clears pending discard.
    for transition in [0, 1, 2, 3] {
        let mut rt = make_rt();
        click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
        assert!(
            rt.state
                .git
                .owner
                .as_ref()
                .unwrap()
                .pending_discard
                .is_some()
        );
        rt.update(|s, _| {
            let ui = s.git.owner.as_mut().unwrap();
            match transition {
                0 => ui.online(false),
                1 => ui.show(false),
                2 => ui.activate(false),
                _ => ui.detach_session(),
            }
        });
        settle(&mut rt);
        assert!(
            rt.state
                .git
                .owner
                .as_ref()
                .unwrap()
                .pending_discard
                .is_none(),
            "transition {transition} must close pending discard modal"
        );
    }

    // Disappearing target row on status refresh dismisses the modal; stale index disables Confirm while Cancel remains active.
    let mut rt = make_rt();
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.index_checked = None;
    });
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let confirm = find_node(&tree, theme::DISCARD_CONFIRM).expect("confirm button");
    let cancel = find_node(&tree, theme::DISCARD_CANCEL).expect("cancel button");
    assert!(has_state(confirm, "disabled"));
    assert!(!has_state(cancel, "disabled"));
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.accept(
            Lane::Changes,
            Value::Changes(vec![], None, ui.index_revision),
        );
    });
    settle(&mut rt);
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .is_none(),
        "modal must close automatically when targeted row disappears"
    );

    // Adding an unstaged edit to a staged file while the modal is open escalates scope -> dismisses modal.
    let staged_only = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![modified("src/lib.rs", true, false)],
        vec![],
    );
    let mut rt = Runtime::new(
        staged_only,
        render_panel,
        (420.0, 640.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);
    click(&mut rt, "git-row-staged:discard:src/lib.rs");
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .as_ref()
            .is_some_and(|pending| pending.also_unstaged.is_empty())
    );
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.accept(
            Lane::Changes,
            Value::Changes(
                vec![modified("src/lib.rs", true, true)],
                None,
                ui.index_revision,
            ),
        );
    });
    settle(&mut rt);
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .pending_discard
            .is_none(),
        "modal must close when status refresh adds unstaged edits to a staged discard target"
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
            req.header.starts_with("POST ") && req.header.contains("/git-discard/confirmed HTTP/"),
            "expected POST git-discard, got {}",
            req.header
        );
        assert_eq!(
            req.body,
            serde_json::json!({"paths": ["src/lib.rs"], "staged": false, "alsoUnstaged":[]})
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
        assert!(req.header.contains("/git-discard/confirmed HTTP/"));
        assert_eq!(
            req.body,
            serde_json::json!({"paths": ["src/staged.rs"], "staged": true, "alsoUnstaged":[]})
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

        let tree = rt.accessibility_json();
        assert!(
            find_node(&tree, "git-bulk-discard-unstaged").is_none(),
            "stage action line must not render a trailing discard button"
        );
        assert!(
            find_node(&tree, "git-bulk-discard-staged").is_none(),
            "unstage action line must not render a trailing discard button"
        );

        click(&mut rt, "git-row-unstaged:discard:a.rs");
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
            serde_json::json!({"paths": ["a.rs", "b.rs", "c.rs"], "staged": false, "alsoUnstaged":[]})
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
fn discard_distinguishes_route_404_domain_404_and_400_refusal() {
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

        // Generic route 404 -> localized unsupported message.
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

        // Domain 404 (missing worktree folder) preserves server message instead of claiming unsupported.
        click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
        click(&mut rt, theme::DISCARD_CONFIRM);
        let req = http.accept().await;
        req.reply(
            404,
            serde_json::json!({"error": "Worktree folder is missing"}),
        )
        .await;
        wait(wake_rx.recv()).await.unwrap();
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert_eq!(
                owner.mutation_message,
                Some((false, GitMessage::Raw("Worktree folder is missing".into())))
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
fn discard_dialog_mounts_as_window_overlay_beyond_narrow_panel_width() {
    let state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![modified("src/lib.rs", false, true)],
        vec![],
    );
    fn render_window_with_narrow_panel(
        s: &crate::State,
        cx: &mut rune::Cx<crate::State>,
    ) -> rune::El {
        use rune_theme_codenomad::layout::Layout;
        crate::strings::with_locale("en", || {
            crate::settings::render(s, cx, |_| {
                let shell_row =
                    rune::row()
                        .full_width()
                        .full_height()
                        .child(panel(s, 260.0, rune::el()));
                rune_theme_codenomad::layout::with_overlays(
                    shell_row,
                    discard_overlay(s).into_iter().collect(),
                )
            })
        })
    }
    let mut rt = Runtime::new(
        state,
        render_window_with_narrow_panel,
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);

    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    let dialog = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some(theme::DISCARD_DIALOG))
        .expect("window-level discard dialog");
    assert!(
        dialog.rect[2] > 360.0 && dialog.rect[2] <= 421.0,
        "discard dialog must use window overlay width (up to 420px) instead of 260px panel width, got {:?}",
        dialog.rect
    );
    assert!(
        dialog.rect[0] > 200.0,
        "discard dialog must center inside the 960px window, got {:?}",
        dialog.rect
    );
}
