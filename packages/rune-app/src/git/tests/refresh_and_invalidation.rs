use super::*;
use codenomad_client::transport::WorkspaceEvent;

#[test]
fn status_moves_an_open_file_without_opening_sidebar_selection() {
    let mut ui = ui();
    let unstaged = change("file.rs", false, false, 2);
    statuses(&mut ui, vec![unstaged]);
    let id = ui.changes.current.clone().unwrap();
    assert!(!ui.has_preview());
    ui.replace_preview(Preview::local(ui.changes.find(&id).unwrap()));
    let mut staged = change("file.rs", true, false, 2);
    staged.unstaged = None;
    statuses(&mut ui, vec![staged]);
    assert_eq!(
        ui.preview.as_ref().unwrap().source,
        Source::Local(Section::Staged)
    );
    statuses(&mut ui, vec![]);
    assert!(!ui.has_preview());
}

#[test]
fn status_before_a_reader_gesture_cannot_close_its_new_target() {
    let mut ui = ui();
    statuses(&mut ui, vec![change("a", false, false, 1)]);
    let revision = ui.preview_revision;
    let row = ui
        .changes
        .find(ui.changes.current.as_ref().unwrap())
        .unwrap();
    ui.replace_preview(Preview::local(row));
    ui.accept(
        Lane::Changes,
        Value::Changes(vec![], Some(revision), ui.index_revision),
    );
    assert!(ui.has_preview());
    statuses(&mut ui, vec![]);
    assert!(!ui.has_preview());
}

#[test]
fn passive_status_moves_a_reader_opened_during_the_read() {
    let mut ui = ui();
    let mut row = change("a", false, false, 1);
    statuses(&mut ui, vec![row.clone()]);
    let request_revision = ui.preview_revision;
    let selected = ui
        .changes
        .find(ui.changes.current.as_ref().unwrap())
        .unwrap();
    ui.replace_preview(Preview::local(selected));
    assert_ne!(ui.preview_revision, request_revision);
    row.staged = row.unstaged.take();
    ui.accept(
        Lane::Changes,
        Value::Changes(vec![row], None, ui.index_revision),
    );
    assert_eq!(
        ui.preview.as_ref().unwrap().source,
        Source::Local(Section::Staged)
    );
}

#[test]
fn whitespace_preference_does_not_close_a_diff_using_the_cached_status() {
    let mut ui = ui();
    ui.hide_whitespace = false;
    statuses(&mut ui, vec![change("a", false, true, 1)]);
    let selected = ui
        .changes
        .find(ui.changes.current.as_ref().unwrap())
        .unwrap();
    ui.replace_preview(Preview::local(selected));
    ui.set_hide_whitespace(true);
    assert_eq!(ui.changes.count(), 0);
    assert!(ui.has_preview());
    ui.requests.slot_mut(Lane::Changes).dirty = false;
    statuses(&mut ui, vec![change("a", false, false, 1)]);
    assert!(ui.has_preview());
}

#[test]
fn branch_hint_holds_index_actions_until_the_new_label_is_read() {
    let mut ui = ui();
    ui.mode = Mode::Changes;
    ui.shown = true;
    ui.online = true;
    statuses(&mut ui, vec![change("a", true, false, 1)]);
    ui.changes.draft = TextEdit::new("a");
    assert!(ui.can_commit());
    let row = ui
        .changes
        .find(ui.changes.current.as_ref().unwrap())
        .unwrap();
    ui.replace_preview(Preview::local(row));
    ui.shown = false;
    assert!(!ui.requests.slot(Lane::Preview).dirty);
    ui.event(&WorkspaceEvent::WorktreesChanged {
        workspace_id: "workspace".into(),
    });
    assert!(ui.requests.slot(Lane::Preview).dirty);
    ui.shown = true;
    assert!(!ui.can_commit());
    let mut inventory = ui.inventory.clone().unwrap();
    inventory.trees[0].branch = Some("feature".into());
    ui.requests.slot_mut(Lane::Worktrees).dirty = false;
    ui.accept(Lane::Worktrees, Value::Worktrees(inventory));
    assert_eq!(ui.tree().unwrap().branch.as_deref(), Some("feature"));
    assert!(!ui.can_commit());
    ui.requests.slot_mut(Lane::Changes).dirty = false;
    statuses(&mut ui, vec![change("a", true, false, 1)]);
    assert!(ui.can_commit());
}

#[test]
fn refresh_revalidates_the_checkout_even_when_the_inventory_was_cached() {
    let mut ui = ui();
    ui.select_tree("other".into());
    ui.replace_preview(Preview {
        path: "a".into(),
        source: Source::Commit {
            id: "a".into(),
            subject: "a".into(),
        },
        original_path: None,
    });
    let mut inventory = ui.inventory.clone().unwrap();
    inventory.trees.retain(|tree| tree.slug == "root");
    ui.mode = Mode::History;
    ui.refresh();
    assert!(ui.requests.slot(Lane::Worktrees).dirty);
    ui.accept(Lane::Worktrees, Value::Worktrees(inventory));
    assert_eq!(ui.tree().unwrap().slug, "root");
    assert!(!ui.has_preview());
}

#[test]
fn refresh_in_every_mode_requires_status_even_when_the_checkout_is_unchanged() {
    for mode in [Mode::Workspace, Mode::History, Mode::Changes] {
        let mut ui = ui();
        ui.mode = Mode::Changes;
        let before = vec![change("a", true, false, 1)];
        statuses(&mut ui, before.clone());
        ui.changes.draft = TextEdit::new("draft");
        ui.shown = true;
        ui.online = true;
        assert!(ui.can_commit());

        let old_revision = ui.index_revision;
        let inventory = ui.inventory.clone().unwrap();
        // Manually settle the reads without dispatching HTTP.
        ui.online = false;
        ui.set_mode(mode);
        ui.refresh();
        ui.requests.slot_mut(Lane::Worktrees).dirty = false;
        ui.accept(Lane::Worktrees, Value::Worktrees(inventory));
        ui.set_mode(Mode::Changes);
        ui.online = true;
        assert!(ui.requests.slot(Lane::Changes).dirty);
        assert!(!ui.can_commit());
        ui.accept(Lane::Changes, Value::Changes(before, None, old_revision));
        assert!(!ui.can_commit());

        ui.requests.slot_mut(Lane::Changes).dirty = false;
        statuses(&mut ui, vec![change("b", true, false, 1)]);
        assert_eq!(
            ui.changes.section(Section::Staged).next().unwrap().id.path,
            "b"
        );
        assert!(ui.can_commit());
    }
}

#[test]
fn refreshed_inventory_detects_a_branch_switch_without_a_stream_hint() {
    let mut ui = ui();
    ui.mode = Mode::Changes;
    ui.online = true;
    ui.shown = true;
    statuses(&mut ui, vec![change("a", true, false, 1)]);
    ui.changes.draft = TextEdit::new("a");
    assert!(ui.can_commit());
    let row = ui
        .changes
        .find(ui.changes.current.as_ref().unwrap())
        .unwrap();
    ui.replace_preview(Preview::local(row));
    let mut inventory = ui.inventory.clone().unwrap();
    inventory.trees[0].branch = Some("new".into());
    ui.accept(Lane::Worktrees, Value::Worktrees(inventory));
    assert!(ui.has_preview());
    assert!(ui.requests.slot(Lane::Preview).dirty);
    assert!(!ui.can_commit());
    ui.requests.slot_mut(Lane::Changes).dirty = false;
    statuses(&mut ui, vec![change("a", true, false, 1)]);
    assert!(ui.can_commit());
}

#[test]
fn inventory_head_change_on_the_same_branch_invalidates_checkout_content() {
    let mut ui = ui();
    ui.mode = Mode::Changes;
    ui.shown = true;
    ui.online = true;
    let rows = vec![change("a", true, false, 1)];
    statuses(&mut ui, rows.clone());
    ui.changes.draft = TextEdit::new("draft");
    assert!(ui.can_commit());
    let row = ui.changes.section(Section::Staged).next().unwrap();
    ui.replace_preview(Preview::local(row));

    let old_revision = ui.index_revision;
    let mut inventory = ui.inventory.clone().unwrap();
    let head = "b".repeat(40);
    inventory.trees[0].head = Some(head.clone());
    ui.accept(Lane::Worktrees, Value::Worktrees(inventory));
    assert_eq!(ui.tree().unwrap().head.as_deref(), Some(head.as_str()));
    assert_eq!(ui.tree().unwrap().branch.as_deref(), Some("main"));
    assert!(ui.has_preview());
    assert!(ui.requests.slot(Lane::Preview).dirty);
    assert!(ui.requests.slot(Lane::History).dirty);
    ui.accept(
        Lane::Changes,
        Value::Changes(rows.clone(), None, old_revision),
    );
    assert!(!ui.can_commit());
    ui.requests.slot_mut(Lane::Changes).dirty = false;
    statuses(&mut ui, rows);
    assert!(ui.can_commit());
}

#[test]
fn invalidated_status_cannot_remove_the_diff_before_its_trailing_read() {
    let mut ui = ui();
    let row = change("a", false, false, 1);
    statuses(&mut ui, vec![row.clone()]);
    let selected = ui
        .changes
        .find(ui.changes.current.as_ref().unwrap())
        .unwrap();
    ui.replace_preview(Preview::local(selected));
    ui.filesystem_hint();
    statuses(&mut ui, vec![]);
    assert!(ui.has_preview());
    assert_eq!(ui.changes.count(), 0);
    ui.passive_due = None;
    statuses(&mut ui, vec![row]);
    assert!(ui.has_preview());
}

#[test]
fn repeated_file_hints_keep_rows_and_path_actions_but_suspend_commit() {
    let mut ui = ui();
    ui.mode = Mode::Changes;
    ui.shown = true;
    ui.online = true;
    ui.changes.draft = TextEdit::new("a");
    let hint = WorkspaceEvent::FilesChanged {
        workspace_id: "workspace".into(),
        changes: vec![codenomad_client::transport::DirectoryChange {
            directory: "D:/repo".into(),
            path: ".".into(),
        }],
    };
    for step in 1..=4 {
        ui.clock = f64::from(step - 1);
        ui.event(&hint);
        statuses(
            &mut ui,
            (0..step)
                .map(|n| change(n.to_string(), true, false, 1))
                .collect(),
        );
        assert_eq!(ui.changes.count(), step as usize);
        assert!(ui.can_change_index());
        assert!(!ui.can_commit());
    }
}

#[test]
fn retrying_a_failed_passive_status_cannot_rearm_the_old_index() {
    let mut ui = ui();
    ui.mode = Mode::Changes;
    ui.shown = true;
    ui.online = true;
    ui.changes.draft = TextEdit::new("a");
    let rows = vec![change("a", true, false, 1)];
    statuses(&mut ui, rows.clone());
    assert!(ui.can_commit());
    ui.read_failed(Lane::Changes, "status unavailable".into());
    ui.requests.slot_mut(Lane::Changes).error = None;
    assert!(!ui.can_commit());
    statuses(&mut ui, rows);
    assert!(ui.can_commit());
}

#[test]
fn surviving_preview_is_pinned_again_when_its_row_returns() {
    let mut ui = ui();
    let entries: Vec<_> = (0..=200)
        .map(|n| change(format!("{n:04}"), false, false, u64::from(n == 200)))
        .collect();
    statuses(&mut ui, entries.clone());
    let last = ui.changes.current.clone().unwrap();
    let row = ui.changes.find(&last).unwrap();
    ui.replace_preview(Preview::local(row));
    let first = ui
        .changes
        .visible(Section::Unstaged)
        .next()
        .unwrap()
        .id
        .clone();
    ui.changes.select(first, false, false);
    ui.filesystem_hint();
    statuses(&mut ui, entries[..200].to_vec());
    assert!(ui.has_preview());
    ui.passive_due = None;
    statuses(&mut ui, entries);
    assert!(
        ui.changes
            .visible(Section::Unstaged)
            .any(|row| row.id == last)
    );
}

#[test]
fn switching_modes_and_refresh_owe_failed_reads_but_stale_preferences_cannot_stage() {
    let mut ui = ui();
    ui.mode = Mode::Changes;
    ui.online = true;
    ui.shown = true;
    statuses(&mut ui, vec![change("a", true, false, 1)]);
    ui.changes.draft = TextEdit::new("a");
    assert!(ui.can_commit());
    ui.requests.slot_mut(Lane::Preferences).error =
        Some(GitMessage::Raw("preferences unreadable".into()));
    assert!(!ui.can_commit());
    ui.online = false;
    ui.refresh();
    assert!(ui.requests.slot(Lane::Preferences).dirty);
    ui.requests.slot_mut(Lane::Changes).dirty = false;
    ui.requests.slot_mut(Lane::Changes).error = Some(GitMessage::Raw("status unreadable".into()));
    ui.set_mode(Mode::History);
    assert!(!ui.requests.slot(Lane::Changes).dirty);
    ui.set_mode(Mode::Changes);
    assert!(ui.requests.slot(Lane::Changes).dirty);
}

#[test]
fn file_write_invalidates_changes_and_local_preview_immediately() {
    let mut ui = ui();
    ui.mode = Mode::Changes;
    ui.shown = true;
    ui.online = true;
    let row = change("src/lib.rs", true, false, 1);
    statuses(&mut ui, vec![row.clone()]);
    ui.changes.draft = TextEdit::new("commit msg");
    assert!(ui.can_commit());
    let selected = ui
        .changes
        .find(ui.changes.current.as_ref().unwrap())
        .unwrap();
    ui.replace_preview(Preview::local(selected));
    ui.requests.slot_mut(Lane::Changes).dirty = true;
    ui.requests.slot_mut(Lane::History).dirty = false;
    ui.requests.slot_mut(Lane::Preview).dirty = false;
    // Start a pre-save in-flight Changes read before the save completes.
    ui.demand();
    assert!(ui.requests.slot(Lane::Changes).busy());

    // Even inside the 5s passive cooldown, an explicit in-app save clears the delayed timer,
    // carries over Lane::History invalidation, records last_passive to suppress the SSE echo,
    // cancels/fences the stale in-flight Changes read, and refreshes an open local diff.
    ui.clock = 10.0;
    ui.last_passive = Some(9.5);
    ui.filesystem_hint();
    assert!(ui.passive_due.is_some());
    let prev_revision = ui.index_revision;

    ui.observe_file_write();
    assert!(ui.passive_due.is_none());
    assert!(ui.passive_started.is_none());
    assert_eq!(ui.last_passive, Some(10.0));
    assert_ne!(ui.index_revision, prev_revision);
    assert!(ui.requests.slot(Lane::History).dirty);
    assert!(ui.requests.slot(Lane::Changes).busy() || ui.requests.slot(Lane::Changes).dirty);
    assert!(ui.requests.slot(Lane::Preview).busy() || ui.requests.slot(Lane::Preview).dirty);

    // A stale Changes reply captured at prev_revision must not restore commit authority.
    ui.accept(
        Lane::Changes,
        Value::Changes(vec![row.clone()], None, prev_revision),
    );
    assert!(!ui.can_commit());

    // An immediate SSE echo right after the save respects the 5s cooldown instead of running at +0.1s.
    ui.clock = 10.1;
    ui.filesystem_hint();
    assert_eq!(ui.passive_due, Some(15.0));

    // When no passive cooldown was pending, observe_file_write must not dirty Lane::History.
    ui.passive_due = None;
    ui.passive_started = None;
    ui.requests.slot_mut(Lane::History).dirty = false;
    ui.observe_file_write();
    assert!(!ui.requests.slot(Lane::History).dirty);

    // Commit history previews are immutable and must not be dirtied or re-fetched by working-tree saves
    // even while online with populated content.
    ui.replace_preview(Preview {
        source: Source::Commit {
            id: "a".repeat(40),
            subject: "init".into(),
        },
        path: "src/lib.rs".into(),
        original_path: None,
    });
    ui.accept(
        Lane::Preview,
        Value::Preview(codenomad_client::git::Diff::Binary),
    );
    ui.requests.slot_mut(Lane::Preview).cancel();
    ui.requests.slot_mut(Lane::Preview).dirty = false;
    assert!(ui.reader.content.is_some());
    assert!(!ui.requests.slot(Lane::Preview).busy());
    ui.observe_file_write();
    assert!(!ui.requests.slot(Lane::Preview).dirty);
    assert!(!ui.requests.slot(Lane::Preview).busy());
}

#[test]
fn observe_file_write_respects_workspace_and_connection_fences_and_poll_notices_wiring() {
    let mut s = crate::init();
    let mut owner = ui();
    owner.mode = Mode::Workspace;
    owner.shown = true;
    owner.online = true;
    owner.requests.slot_mut(Lane::Changes).dirty = false;
    let matching_backend = owner.backend.clone();
    let initial_rev = owner.index_revision;
    s.git.owner = Some(owner);

    // Mismatched workspace ID must not invalidate git::Ui.
    let mut other_ws = matching_backend.clone();
    other_ws.workspace = "other-workspace".into();
    crate::git::observe_file_write(&mut s, &other_ws);
    assert_eq!(s.git.owner.as_ref().unwrap().index_revision, initial_rev);
    assert!(
        !s.git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .slot(Lane::Changes)
            .dirty
    );

    // Mismatched HTTP connection must not invalidate git::Ui.
    let mut other_conn = matching_backend.clone();
    other_conn.client = codenomad_client::http::Http::new().unwrap();
    crate::git::observe_file_write(&mut s, &other_conn);
    assert_eq!(s.git.owner.as_ref().unwrap().index_revision, initial_rev);
    assert!(
        !s.git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .slot(Lane::Changes)
            .dirty
    );

    // End-to-end wiring through files::poll_notices with matching backend invalidates git::Ui.
    let mut files_ui = crate::files::Ui::new(
        matching_backend,
        "D:/repo".into(),
        Reads::default(),
        std::sync::Arc::new(|| {}),
    );
    files_ui.fixture_mark_written();
    s.files = Some(files_ui);
    assert!(crate::files::poll_notices(&mut s));
    assert_ne!(s.git.owner.as_ref().unwrap().index_revision, initial_rev);
    assert!(
        s.git
            .owner
            .as_ref()
            .unwrap()
            .requests
            .slot(Lane::Changes)
            .dirty
    );
}
