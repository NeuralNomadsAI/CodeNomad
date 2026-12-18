use super::*;

#[test]
fn history_uses_the_inventory_label_and_falls_back_to_branch_then_slug() {
    let mut state = crate::init();
    let mut owner = ui();
    owner.inventory = Some(Worktrees {
        repository: Repository::Git,
        default_directory: None,
        non_removable: Default::default(),
        trees: vec![
            Worktree {
                slug: "owned-review".into(),
                label: None,
                directory: "D:/repo/review".into(),
                service_directory: None,
                branch: Some("review/feature".into()),
                head: Some("not-a-label".into()),
                missing: false,
            },
            Worktree {
                slug: "detached".into(),
                label: Some("Review checkout".into()),
                directory: "D:/repo/detached".into(),
                service_directory: None,
                branch: None,
                head: Some("not-a-label".into()),
                missing: false,
            },
        ],
    });
    state.git.owner = Some(owner);
    assert_eq!(
        history_worktree(&state, "owned-review"),
        Some("review/feature")
    );
    assert_eq!(
        history_worktree(&state, "detached"),
        Some("Review checkout")
    );
    state
        .git
        .owner
        .as_mut()
        .unwrap()
        .inventory
        .as_mut()
        .unwrap()
        .trees[1]
        .label = None;
    assert_eq!(history_worktree(&state, "detached"), Some("detached"));
    assert_eq!(history_worktree(&state, "foreign"), None);
}

#[test]
fn git_ui_first_inventory_keeps_the_draft_typed_while_loading() {
    let fixture = ui();
    let inventory = fixture.inventory.unwrap();
    let mut ui = Ui::new(
        fixture.backend,
        fixture.root,
        Reads::default(),
        std::sync::Arc::new(|| {}),
    );
    ui.mode = Mode::Changes;
    ui.shown = true;
    ui.online = true;
    ui.changes.draft.replace_text("work in progress");
    ui.accept(Lane::Worktrees, Value::Worktrees(inventory));
    assert_eq!(ui.changes.draft.text, "work in progress");
}

#[test]
fn checkout_switch_preserves_independent_drafts_and_settles_the_submitted_one() {
    let mut ui = ui();
    let root = ui.tree().unwrap().clone();
    ui.changes.draft = TextEdit::new("root draft");
    ui.select_tree("other".into());
    assert!(ui.changes.draft.text.is_empty());
    ui.changes.draft = TextEdit::new("other draft");
    ui.select_tree("root".into());
    assert_eq!(ui.changes.draft.text, "root draft");
    let epoch = ui.tree_epoch;
    ui.select_tree("other".into());
    assert_eq!(ui.changes.draft.text, "other draft");
    ui.settle_mutation(
        epoch,
        &root,
        Mutation::Commit {
            draft: "root draft".into(),
            message: "root draft".into(),
        },
        Ok(()),
    );
    assert_eq!(ui.changes.draft.text, "other draft");
    ui.select_tree("root".into());
    assert!(ui.changes.draft.text.is_empty());
}

#[test]
fn the_linked_conversation_owns_the_git_target_without_a_root_fallback() {
    let mut ui = ui();
    let mut backend = ui.backend.clone();
    backend.session = "linked-session".into();
    assert!(ui.bind_placed(&backend, Some("other")));
    assert_eq!(ui.tree().unwrap().slug, "other");
    assert!(ui.bind(&backend));
    assert_eq!(ui.tree().unwrap().slug, "other");
    let mut inventory = ui.inventory.clone().unwrap();
    inventory.trees.retain(|tree| tree.slug == "root");
    ui.accept(Lane::Worktrees, Value::Worktrees(inventory));
    assert!(ui.tree().is_none());
    assert!(!ui.can_mutate());
}

#[test]
fn late_worktree_inventory_syncs_the_tree_without_closing_a_session_link() {
    for native in ["D:/other", "/mnt/d/other"] {
        let mut s = crate::init();
        let mut owner = ui();
        let mut inventory = owner.inventory.take().unwrap();
        inventory
            .trees
            .iter_mut()
            .find(|tree| tree.slug == "other")
            .unwrap()
            .service_directory = Some("/mnt/d/other".into());
        let mut backend = owner.backend.clone();
        backend.session_directory = Some(native.into());
        assert!(owner.bind_placed(&backend, Some("other")));
        s.files = Some(crate::files::Ui::new(
            backend.clone(),
            "D:/repo".into(),
            s.reads.clone(),
            s.wake.clone(),
        ));
        s.git.owner = Some(owner);
        let (_, directory) = super::super::file_link_scope(&s).unwrap();
        assert_eq!(directory, native);
        assert!(crate::files::open_session_path(
            &mut s,
            &backend,
            native.into(),
            "notes.txt".into()
        ));
        let scope = s.files.as_ref().unwrap().document.scope();

        let publish = |s: &mut crate::State, inventory| {
            s.git
                .owner
                .as_mut()
                .unwrap()
                .accept(Lane::Worktrees, Value::Worktrees(inventory));
            super::super::binding::sync_files(s);
        };
        publish(&mut s, inventory.clone());
        let files = s.files.as_ref().unwrap();
        assert_eq!(files.tree.directory(), "D:/other");
        assert_eq!(
            files
                .reader
                .target()
                .map(|target| target.directory.as_str()),
            Some(native)
        );
        assert_eq!(
            files.document.scope(),
            scope,
            "tree sync must not reopen the reader"
        );
        assert_eq!(super::super::file_link_scope(&s).unwrap().1, "D:/other");

        inventory.trees.retain(|tree| tree.slug == "root");
        publish(&mut s, inventory);
        assert!(
            !crate::files::has_preview(&s),
            "authoritative removal still closes the reader"
        );
    }
}

#[test]
#[cfg(feature = "test-support")]
fn removing_a_session_worktree_closes_the_hidden_workspace_reader_without_forgetting_edits() {
    let mut s = crate::init();
    let mut owner = ui();
    let backend = owner.backend.clone();
    assert!(owner.bind_placed(&backend, Some("other")));
    let linked = owner.tree().unwrap().directory.clone();
    let current = owner.inventory.clone().unwrap();
    let mut files = crate::files::Ui::new(
        backend.clone(),
        linked.clone(),
        s.reads.clone(),
        s.wake.clone(),
    )
    .with_documents(s.documents.clone(), "tab-0".into());
    files.online(true);
    files.open("draft.txt".into());
    files.reader.scene(Ok(codenomad_client::files::Preview {
        workspace_id: backend.workspace.clone(),
        path: "draft.txt".into(),
        bytes: b"original".to_vec(),
        version: Some("v1".into()),
    }));
    files.document.poll(&mut files.reader);
    let scope = files.document.scope();
    files
        .document
        .input(scope)
        .replace_text("unsaved linked draft");
    files.document.changed(scope);
    assert!(s.documents.has_tab_edits("tab-0"));
    s.files = Some(files);
    s.git.owner = Some(owner);

    let publish = |s: &mut crate::State, list: Worktrees| {
        s.git
            .owner
            .as_mut()
            .unwrap()
            .accept(Lane::Worktrees, Value::Worktrees(list));
        super::super::binding::sync_files(s);
    };
    publish(
        &mut s,
        Worktrees {
            trees: vec![],
            ..current.clone()
        },
    );
    assert!(
        crate::files::has_preview(&s),
        "empty inventory does not establish removal"
    );
    publish(&mut s, current.clone());
    assert!(
        crate::files::has_preview(&s),
        "an unchanged inventory keeps reading"
    );

    let mut removed = current;
    removed.trees.retain(|tree| tree.slug == "root");
    publish(&mut s, removed);
    assert!(!crate::files::has_preview(&s));
    assert!(
        s.git.owner.as_ref().unwrap().tree().is_none(),
        "inventory absence does not relabel a session"
    );
    assert!(s.documents.has_tab_edits("tab-0"));

    super::super::connected_placed(&mut s, &backend, "root");
    assert_eq!(s.files.as_ref().unwrap().tree.directory(), "D:/repo");
    assert!(!crate::files::has_preview(&s), "no implicit root-file read");
    let files = s.files.as_mut().unwrap();
    files.browse(linked);
    files.open("draft.txt".into());
    assert_eq!(files.document.edit().text, "unsaved linked draft");
}

#[test]
fn browsing_another_checkout_does_not_change_the_session_placement() {
    let mut s = crate::init();
    let mut owner = ui();
    owner.select_tree("other".into());
    assert_eq!(owner.tree().unwrap().slug, "other");
    s.git.owner = Some(owner);
    assert_eq!(placement(&s), Some("root"));
    assert!(placeable(&s, "other"));
    assert!(!placeable(&s, "root"));
    assert!(!placeable(&s, "unregistered"));
    let owner = s.git.owner.as_mut().unwrap();
    let confirmed = owner.backend.clone();
    assert!(owner.bind_placed(&confirmed, Some("other")));
    assert_eq!(placement(&s), Some("other"));
}

#[test]
fn reads_cannot_release_a_placement_without_a_terminal_reply() {
    let mut s = crate::init();
    let owner = ui();
    let base = owner.backend.base.clone();
    let members = std::collections::HashSet::from([owner.backend.session.clone()]);
    s.git.owner = Some(owner);
    let lost = PlacementHold {
        members: members.clone(),
        answered: false,
    };
    hold_placement(&mut s, lost.clone());
    release_placement(&mut s, &base, &lost);
    assert!(placement_unconfirmed(&s));
    let settled = PlacementHold {
        members,
        answered: true,
    };
    release_placement(&mut s, &base, &settled);
    assert!(placement_unconfirmed(&s));
    hold_placement(&mut s, settled.clone());
    release_placement(&mut s, &base, &settled);
    assert!(!placement_unconfirmed(&s));
}

#[test]
fn changing_session_closes_preview_and_resets_manually_selected_worktree() {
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
    let mut backend = ui.backend.clone();
    backend.session = "new-session".into();
    assert!(ui.bind(&backend));
    assert!(!ui.has_preview());
    assert_eq!(ui.tree().unwrap().slug, "root");

    // Switching to another session (including session-new) preserves a non-empty commit draft
    // in a manually selected checkout instead of resetting Changes.
    ui.select_tree("other".into());
    ui.changes.draft = rune::edit::TextEdit::new("wip commit");
    backend.session = "newer-session".into();
    assert!(ui.bind(&backend));
    assert_eq!(ui.tree().unwrap().slug, "other");
    assert_eq!(ui.changes.draft.text, "wip commit");
}

#[test]
fn files_mode_uses_only_the_persisted_source_values() {
    for mode in [Mode::Workspace, Mode::Changes, Mode::History] {
        assert!(Mode::restore(mode.key()).is_some_and(|saved| saved == mode));
    }
    assert!(Mode::restore("other").is_none());
}
