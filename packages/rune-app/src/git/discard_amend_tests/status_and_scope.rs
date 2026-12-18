use super::*;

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
