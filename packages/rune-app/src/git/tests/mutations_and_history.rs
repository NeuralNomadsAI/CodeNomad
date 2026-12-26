use super::*;
use codenomad_client::git::Commit;

#[test]
fn git_ui_hiding_history_suspends_selected_commit_details_until_reopen() {
    let mut ui = ui();
    ui.mode = Mode::History;
    ui.shown = true;
    ui.online = true;
    let head = ui.tree().unwrap().head.clone().unwrap();
    ui.history.page = Some(Page {
        head: Some(head.clone()),
        commits: vec![Commit {
            id: head.clone(),
            subject: "first".into(),
            author: "Dev".into(),
            date: "2026-01-01T00:00:00Z".into(),
            refs: String::new(),
        }],
        has_more: false,
    });
    ui.select_commit(head);
    assert!(ui.requests.slot(Lane::Details).busy());
    ui.show(false);
    assert!(!ui.requests.slot(Lane::Details).busy());
    ui.show(true);
    assert!(ui.requests.slot(Lane::Details).busy());
}

#[test]
fn the_index_is_read_only_until_a_conversation_can_observe_it() {
    let mut ui = ui();
    ui.online = true;
    ui.shown = true;
    ui.mode = Mode::Changes;
    ui.requests.slot_mut(Lane::Worktrees).dirty = false;
    ui.requests.slot_mut(Lane::Preferences).dirty = false;
    ui.requests.slot_mut(Lane::Changes).dirty = false;
    statuses(&mut ui, vec![change("a.txt", true, false, 1)]);
    ui.changes.draft = TextEdit::new("commit");
    assert!(ui.can_commit());
    ui.backend.session.clear();
    assert!(!ui.can_change_index() && !ui.can_commit());
}

#[test]
fn commit_waits_for_index_display_to_catch_up_after_filesystem_changes() {
    let mut ui = ui();
    ui.online = true;
    ui.shown = true;
    ui.mode = Mode::Changes;
    for lane in [Lane::Worktrees, Lane::Preferences, Lane::Changes] {
        ui.requests.slot_mut(lane).dirty = false;
    }
    statuses(&mut ui, vec![change("a.txt", true, false, 1)]);
    ui.changes.draft = TextEdit::new("commit");
    assert!(ui.can_commit());
    ui.filesystem_hint();
    assert!(!ui.can_commit());
    ui.passive_due = None;
    ui.requests.slot_mut(Lane::Changes).dirty = true;
    assert!(!ui.can_commit());
    statuses(
        &mut ui,
        vec![
            change("a.txt", true, false, 1),
            change("b.txt", true, false, 1),
        ],
    );
    ui.requests.slot_mut(Lane::Changes).dirty = false;
    assert!(ui.can_commit());
    ui.shown = false;
    ui.activate(false);
    ui.activate(true);
    ui.shown = true;
    assert!(!ui.can_commit());
}

#[test]
fn history_refresh_retains_pinned_pages_until_head_changes() {
    fn page(head: &str, commits: &[&str], has_more: bool) -> Page {
        Page {
            head: Some(head.into()),
            has_more,
            commits: commits
                .iter()
                .map(|id| Commit {
                    id: (*id).into(),
                    subject: String::new(),
                    author: String::new(),
                    date: String::new(),
                    refs: String::new(),
                })
                .collect(),
        }
    }
    let mut ui = ui();
    ui.accept(
        Lane::History,
        Value::History(page("a", &["a"], true), false),
    );
    ui.accept(
        Lane::History,
        Value::History(page("a", &["b"], false), true),
    );
    ui.accept(
        Lane::History,
        Value::History(page("a", &["a"], true), false),
    );
    assert_eq!(
        ui.history.page.as_ref().unwrap(),
        &page("a", &["a", "b"], false)
    );
    ui.accept(
        Lane::History,
        Value::History(page("a", &["b"], false), true),
    );
    assert!(ui.requests.slot(Lane::History).error.is_some());
    ui.accept(
        Lane::History,
        Value::History(page("new", &["new", "a"], true), false),
    );
    assert_eq!(
        ui.history.page.as_ref().unwrap(),
        &page("new", &["new", "a"], true)
    );
}

#[test]
fn only_live_history_with_a_different_head_revokes_index_authority() {
    let mut ui = ui();
    ui.mode = Mode::Changes;
    ui.shown = true;
    ui.online = true;
    let rows = vec![change("a", true, false, 1)];
    statuses(&mut ui, rows.clone());
    ui.changes.draft = TextEdit::new("draft");
    assert!(ui.can_commit());
    let checked = ui.index_revision;
    let page = |head| Page {
        head,
        commits: vec![],
        has_more: true,
    };

    ui.mode = Mode::History;
    let current = ui.tree().unwrap().head.clone();
    ui.accept(Lane::History, Value::History(page(current), false));
    assert_eq!(ui.index_revision, checked);
    assert!(!ui.requests.slot(Lane::Worktrees).dirty);

    let previous = Some("b".repeat(40));
    ui.history.page = Some(page(previous.clone()));
    ui.accept(Lane::History, Value::History(page(previous.clone()), true));
    assert_eq!(ui.index_revision, checked);
    assert!(!ui.requests.slot(Lane::Worktrees).dirty);

    ui.accept(Lane::History, Value::History(page(previous.clone()), false));
    assert_eq!(ui.history.page.as_ref().unwrap().head, previous);
    assert!(ui.requests.slot(Lane::Worktrees).dirty);
    assert!(ui.requests.slot(Lane::Changes).dirty);

    ui.mode = Mode::Changes;
    let mut inventory = ui.inventory.clone().unwrap();
    inventory.trees[0].head = previous;
    ui.requests.slot_mut(Lane::Worktrees).dirty = false;
    ui.accept(Lane::Worktrees, Value::Worktrees(inventory));
    ui.accept(Lane::Changes, Value::Changes(rows.clone(), None, checked));
    assert!(!ui.can_commit());
    ui.requests.slot_mut(Lane::Changes).dirty = false;
    statuses(&mut ui, rows);
    assert!(ui.can_commit());
}

#[test]
fn a_git_receipt_after_reattachment_does_not_notify_on_the_new_connection() {
    use crate::files::test_http::{Http, wait};
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut ui = ui();
        let (wake, settled) = codenomad_client::bounded(1);
        ui.backend = http.backend.clone();
        ui.requests = Requests::new(
            ui.backend.clone(),
            Reads::default(),
            std::sync::Arc::new(move || {
                let _ = wake.try_send(());
            }),
        );
        let tree = ui.tree().unwrap().clone();
        ui.requests.mutate(
            ui.tree_epoch,
            tree,
            Mutation::Commit {
                message: "fixture".into(),
                draft: "fixture".into(),
            },
        );
        let request = http.accept().await;
        assert!(
            request.header.starts_with("POST ") && request.header.contains("/git-commit HTTP/")
        );
        ui.backend.client = codenomad_client::http::Http::new().unwrap();
        ui.requests.renew(ui.backend.clone());
        request.reply(204, serde_json::Value::Null).await;
        wait(settled.recv()).await.unwrap();
        assert!(ui.poll_results());
        assert!(ui.requests.mutation.is_none());
        assert!(ui.take_files_invalidation());
        assert!(ui.mutation_notice.is_none());
    });
}

#[test]
fn mutation_settlement_preserves_edits_and_cannot_clear_another_checkout() {
    let mut ui = ui();
    let epoch = ui.tree_epoch;
    let original = ui.tree().unwrap().clone();
    ui.changes.draft = TextEdit::new("different");
    ui.settle_mutation(
        epoch,
        &original,
        Mutation::Commit {
            draft: "old".into(),
            message: "old".into(),
        },
        Ok(()),
    );
    assert_eq!(ui.changes.draft.text, "different");
    assert!(
        ui.mutation_notice
            .take()
            .is_some_and(|(success, _)| success)
    );
    assert!(ui.take_files_invalidation());
    ui.select_tree("other".into());
    ui.changes.draft = TextEdit::new("old");
    ui.settle_mutation(
        epoch,
        &original,
        Mutation::Commit {
            draft: "old".into(),
            message: "old".into(),
        },
        Ok(()),
    );
    assert_eq!(ui.changes.draft.text, "old");
    assert!(ui.mutation_message.is_none());
    assert!(ui.mutation_notice.is_none());
    ui.select_tree("root".into());
    ui.changes.draft = TextEdit::new("old");
    ui.settle_mutation(
        epoch,
        &original,
        Mutation::Commit {
            draft: "old".into(),
            message: "old".into(),
        },
        Ok(()),
    );
    assert_eq!(ui.changes.draft.text, "old");
}

#[test]
fn no_second_commit_until_status_reconciles_and_possible_new_selection_survives() {
    let mut ui = ui();
    let tree = ui.tree().unwrap().clone();
    ui.mode = Mode::Changes;
    ui.shown = true;
    ui.online = true;
    let changes = vec![change("a", true, false, 1), change("b", false, false, 0)];
    statuses(&mut ui, changes.clone());
    ui.changes.draft = TextEdit::new("commit draft");
    assert!(ui.can_commit());
    ui.settle_mutation(
        ui.tree_epoch,
        &tree,
        Mutation::Commit {
            draft: "commit draft".into(),
            message: "commit draft".into(),
        },
        Err("connection lost after dispatch".into()),
    );
    assert!(!ui.can_commit());
    ui.requests.slot_mut(Lane::Changes).dirty = false;
    ui.requests.slot_mut(Lane::Changes).error = Some(GitMessage::Raw("read failed".into()));
    assert!(!ui.can_commit());
    ui.requests.slot_mut(Lane::Changes).error = None;
    statuses(&mut ui, changes);
    assert!(ui.can_commit());
    let id = Id {
        section: Section::Unstaged,
        path: "b".into(),
    };
    let selection_revision = ui.changes.selection_revision;
    ui.changes.select(id.clone(), true, false);
    ui.settle_mutation(
        ui.tree_epoch,
        &tree,
        Mutation::Paths(Section::Staged, vec!["a".into()], selection_revision),
        Ok(()),
    );
    assert!(ui.changes.bulk.contains(&id));
    ui.settle_mutation(
        ui.tree_epoch,
        &tree,
        Mutation::Paths(
            Section::Staged,
            vec!["a".into()],
            ui.changes.selection_revision,
        ),
        Ok(()),
    );
    assert!(ui.changes.bulk.is_empty());
}

/// The browser recovery (`launcher::reopen::apply`) keeps the connection and gets a new folder ID.
#[test]
fn a_reopened_folder_takes_the_commit_to_its_new_id() {
    use crate::files::test_http::Http;
    let http = Http::attested("installation", &[]);
    crate::platform::block_on(async {
        let mut ui = ui();
        ui.backend = http.backend.clone();
        ui.requests = Requests::new(
            ui.backend.clone(),
            Reads::default(),
            std::sync::Arc::new(|| {}),
        );
        let mut reopened = http.backend.clone();
        reopened.workspace = "reopened".into();
        ui.follow_server(&reopened);
        assert!(ui.bind_placed(&reopened, Some("root")));
        assert!(ui.worktrees_fresh, "the cached inventory would do");
        let tree = ui.tree().unwrap().clone();
        let commit = Mutation::Commit {
            message: "fixture".into(),
            draft: "fixture".into(),
        };
        ui.requests.mutate(ui.tree_epoch, tree, commit);
        let request = http.accept().await;
        assert!(
            request.header.starts_with("POST /api/workspaces/reopened/")
                && request.header.contains("/git-commit HTTP/"),
            "{}",
            request.header
        );
    });
}
