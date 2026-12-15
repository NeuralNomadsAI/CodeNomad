use super::{discard_amend_tests::*, *};
use crate::files::test_http::{Http, wait};
use codenomad_client::git::{Commit, Details};
use rune::{Env, Runtime};

#[test]
fn amend_toggle_hidden_without_staged_prefills_when_staged_and_disables_on_unborn_repo() {
    let head = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_owned();
    // When nothing is staged and amend is OFF, the amend checkbox is not rendered.
    let unstaged_only = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some(head.clone()),
        vec![modified("src/lib.rs", false, true)],
        vec![Commit {
            id: head.clone(),
            subject: "feat: initial commit".into(),
            author: "Dev".into(),
            date: "2026-11-29T00:00:00Z".into(),
            refs: "HEAD -> main".into(),
        }],
    );
    let mut rt = Runtime::new(
        unstaged_only,
        render_panel,
        (420.0, 640.0),
        Env::new(true, 1.0),
    );
    settle(&mut rt);
    let tree = rt.accessibility_json();
    assert!(
        find_node(&tree, "git-commit-amend").is_none(),
        "amend checkbox must not appear when nothing is staged"
    );

    // With at least one staged change, the amend checkbox appears and pre-fills HEAD's subject.
    let state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some(head.clone()),
        vec![modified("src/lib.rs", true, false)],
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

    // Without a commit message and amend OFF, commit is disabled.
    assert!(!rt.state.git.owner.as_ref().unwrap().can_commit());

    // Toggling Amend ON pre-fills the last commit subject and enables commit.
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

    // Turning Amend OFF clears the untouched auto-prefilled draft so it never leaks to normal commits.
    click(&mut rt, "git-commit-amend");
    assert!(
        rt.state
            .git
            .owner
            .as_ref()
            .unwrap()
            .changes
            .draft
            .text
            .is_empty()
    );

    // Typing a custom message and toggling Amend ON/OFF preserves the custom draft.
    rt.update(|s, _| {
        s.git.owner.as_mut().unwrap().changes.draft = TextEdit::new("fix: keep my draft");
    });
    settle(&mut rt);
    click(&mut rt, "git-commit-amend");
    assert_eq!(
        rt.state.git.owner.as_ref().unwrap().changes.draft.text,
        "fix: keep my draft"
    );
    // If staged changes are later cleared while Amend is ON, the checked box remains visible so
    // the user can still turn it off, then disappears once unchecked.
    rt.update(|s, _| {
        let owner = s.git.owner.as_mut().unwrap();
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
    assert!(
        find_node(&rt.accessibility_json(), "git-commit-amend").is_some(),
        "active amend toggle must stay visible until unchecked"
    );
    click(&mut rt, "git-commit-amend");
    assert_eq!(
        rt.state.git.owner.as_ref().unwrap().changes.draft.text,
        "fix: keep my draft"
    );
    assert!(
        find_node(&rt.accessibility_json(), "git-commit-amend").is_none(),
        "amend toggle hides again once unchecked with 0 staged files"
    );

    // Unborn repository (head: None, no commits) with a staged file: amend checkbox is disabled
    // and has no hardcoded "HEAD".
    let unborn = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        None,
        vec![modified("src/lib.rs", true, false)],
        vec![],
    );
    let mut rt = Runtime::new(unborn, render_panel, (420.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    let checkbox = find_node(&tree, "git-commit-amend").expect("amend checkbox");
    assert!(has_state(checkbox, "disabled"));
    assert!(
        !checkbox["name"]
            .as_str()
            .unwrap_or_default()
            .contains("HEAD"),
        "unborn amend label must not hardcode HEAD: {}",
        checkbox["name"]
    );
    assert!(!rt.state.git.owner.as_ref().unwrap().can_amend());
}

#[test]
fn replace_is_disabled_when_head_is_detached() {
    let mut state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("a".repeat(40)),
        vec![modified("src/lib.rs", true, false)],
        vec![],
    );
    state
        .git
        .owner
        .as_mut()
        .unwrap()
        .inventory
        .as_mut()
        .unwrap()
        .trees[0]
        .branch = None;
    let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);
    let tree = rt.accessibility_json();
    assert!(has_state(
        find_node(&tree, "git-commit-amend").unwrap(),
        "disabled"
    ));
    rt.update(|s, _| {
        let ui = s.git.owner.as_mut().unwrap();
        ui.changes.amend = true;
        ui.changes.draft = TextEdit::new("replacement");
    });
    settle(&mut rt);
    let tree = rt.accessibility_json();
    assert!(has_state(
        find_node(&tree, "git-commit").unwrap(),
        "disabled"
    ));
}

#[test]
fn git_ui_amend_accepts_an_empty_head_message_without_refetching() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake, ready) = codenomad_client::bounded(1);
        let head = "a".repeat(40);
        let mut state = make_state(
            http.backend.clone(),
            std::sync::Arc::new(move || {
                let _ = wake.try_send(());
            }),
            Some(head.clone()),
            vec![modified("a.rs", true, false)],
            vec![],
        );
        let ui = state.git.owner.as_mut().unwrap();
        ui.toggle_amend();
        let request = http.accept().await;
        assert!(request.header.contains(&format!("/git-history/{head}")));
        request
            .reply(200, serde_json::json!({"id":head,"message":"","files":[]}))
            .await;
        wait(ready.recv()).await.unwrap();
        assert!(ui.poll(1.0));
        assert!(ui.changes.draft.text.is_empty());
        assert!(!ui.requests.slot(Lane::AmendDetails).busy());
    });
}

#[test]
fn amend_rejects_stale_history_and_loads_full_multiline_commit_body_from_details() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = codenomad_client::bounded(4);
        let wake: Wake = std::sync::Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let old_head = "1".repeat(40);
        let live_head = "2".repeat(40);
        // Simulate stale history.page pointing at old_head while tree.head is already live_head.
        let state = make_state(
            http.backend.clone(),
            wake,
            Some(live_head.clone()),
            vec![modified("src/lib.rs", true, false)],
            vec![],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        rt.update(|s, _| {
            let ui = s.git.owner.as_mut().unwrap();
            ui.history.page = Some(Page {
                head: Some(old_head.clone()),
                commits: vec![Commit {
                    id: old_head,
                    subject: "stale previous commit".into(),
                    author: "Dev".into(),
                    date: "2026-11-28T00:00:00Z".into(),
                    refs: "".into(),
                }],
                has_more: false,
            });
            ui.requests.slot_mut(Lane::History).dirty = true;
        });
        settle(&mut rt);

        // Toggling Amend ON must NOT prefill from stale history; it must request AmendDetails for live_head.
        click(&mut rt, "git-commit-amend");
        assert!(
            rt.state
                .git
                .owner
                .as_ref()
                .unwrap()
                .changes
                .draft
                .text
                .is_empty(),
            "stale history page must never prefill Amend draft"
        );

        let req = http.accept().await;
        assert!(
            req.header.starts_with("GET ")
                && req.header.contains(&format!("/git-history/{live_head}")),
            "expected GET git-history details for live HEAD, got {}",
            req.header
        );
        let full_message = "feat: live commit subject\n\nDetailed commit body paragraph.";
        req.reply(
            200,
            serde_json::json!({
                "id": live_head,
                "message": full_message,
                "files": []
            }),
        )
        .await;
        wait(wake_rx.recv()).await.unwrap();

        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert_eq!(owner.changes.draft.text, full_message);
        });

        // Also verify upgrading an untouched subject-only prefill to full multi-line body when AmendDetails arrives.
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            owner.changes.draft = TextEdit::new("feat: live commit subject");
            owner.changes.amend_prefilled = Some("feat: live commit subject".into());
            owner.accept(
                Lane::AmendDetails,
                Value::AmendDetails(Details {
                    id: live_head.clone(),
                    message: full_message.into(),
                    files: vec![],
                }),
            );
            assert_eq!(owner.changes.draft.text, full_message);
        });
    });
}

#[test]
fn amend_details_never_clobbers_selected_history_commit_on_success_or_error() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = codenomad_client::bounded(4);
        let wake: Wake = std::sync::Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let live_head = "2".repeat(40);
        let selected_commit = "3".repeat(40);
        let state = make_state(
            http.backend.clone(),
            wake,
            Some(live_head.clone()),
            vec![modified("src/lib.rs", true, false)],
            vec![],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        rt.update(|s, _| {
            let ui = s.git.owner.as_mut().unwrap();
            ui.history.selected = Some(selected_commit.clone());
            ui.history.details = Some(Details {
                id: selected_commit.clone(),
                message: "feat: older commit C\n\nBody of commit C.".into(),
                files: vec![],
            });
        });
        settle(&mut rt);

        // 1. Toggle Amend ON -> fetches AmendDetails for HEAD; simulate 500 error.
        click(&mut rt, "git-commit-amend");
        let req = http.accept().await;
        assert!(req.header.contains(&format!("/git-history/{live_head}")));
        req.reply(500, serde_json::json!({"error": "temporary failure"}))
            .await;
        wait(wake_rx.recv()).await.unwrap();
        rt.update(|s, _| {
            let ui = s.git.owner.as_mut().unwrap();
            assert!(ui.poll_results());
            // History Details slot and selected commit C must be completely untouched by Amend error.
            assert!(ui.requests.slot(Lane::Details).error.is_none());
            assert_eq!(
                ui.history.details.as_ref().map(|d| d.id.as_str()),
                Some(selected_commit.as_str())
            );
            // Reset AmendDetails slot and re-toggle to test success path too.
            ui.changes.amend = false;
            *ui.requests.slot_mut(Lane::AmendDetails) = Default::default();
        });
        settle(&mut rt);

        // 2. Toggle Amend ON again -> 200 OK with HEAD multi-line body.
        click(&mut rt, "git-commit-amend");
        let req = http.accept().await;
        assert!(req.header.contains(&format!("/git-history/{live_head}")));
        let head_body = "feat: live HEAD\n\nFull HEAD body.";
        req.reply(
            200,
            serde_json::json!({
                "id": live_head,
                "message": head_body,
                "files": []
            }),
        )
        .await;
        wait(wake_rx.recv()).await.unwrap();
        rt.update(|s, _| {
            let ui = s.git.owner.as_mut().unwrap();
            assert!(ui.poll_results());
            assert_eq!(ui.changes.draft.text, head_body);
            // Selected History commit C is still intact when user switches back to History!
            assert_eq!(
                ui.history.selected.as_deref(),
                Some(selected_commit.as_str())
            );
            let details = ui
                .history
                .details
                .as_ref()
                .expect("history commit C details");
            assert_eq!(details.id, selected_commit);
            assert_eq!(details.message, "feat: older commit C\n\nBody of commit C.");
        });
    });
}

#[test]
fn amend_refuses_an_activation_from_a_stale_head_render() {
    let displayed = "a".repeat(40);
    let mut state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some("b".repeat(40)),
        vec![modified("src/lib.rs", true, false)],
        vec![],
    );
    let ui = state.git.owner.as_mut().unwrap();
    ui.changes.amend = true;
    ui.changes.draft = TextEdit::new("replacement");
    assert!(ui.can_commit());
    ui.commit(Some((&displayed, "main")));
    assert!(ui.requests.mutation.is_none());
    ui.commit(Some((&"b".repeat(40), "other")));
    assert!(ui.requests.mutation.is_none());
    assert_eq!(ui.changes.draft.text, "replacement");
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
            vec![modified("src/lib.rs", true, false)],
            vec![Commit {
                id: head.clone(),
                subject: "old subject".into(),
                author: "Dev".into(),
                date: "2026-11-29T00:00:00Z".into(),
                refs: "HEAD -> main".into(),
            }],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        rt.update(|s, _| {
            let ui = s.git.owner.as_mut().unwrap();
            ui.changes.amend_head_message = Some((head.clone(), "old subject".into()));
        });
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
            req.header.starts_with("POST ")
                && req
                    .header
                    .contains(&format!("/git-commit-amend/{head} HTTP/")),
            "expected POST git-commit-amend, got {}",
            req.header
        );
        assert_eq!(
            req.body,
            serde_json::json!({"message": "reworded commit", "reference": "refs/heads/main"})
        );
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

        click(&mut rt, "git-commit");
        let req = http.accept().await;
        assert!(
            req.header
                .contains(&format!("/git-commit-amend/{head} HTTP/"))
        );
        req.reply(409, serde_json::json!({"code":"git_head_changed"}))
            .await;
        wait(wake_rx.recv()).await.unwrap();
        let refreshed_head = "b".repeat(40);
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert!(owner.changes.amend);
            assert_eq!(owner.changes.draft.text, "reworded commit");
            let mut worktrees = owner.inventory.clone().unwrap();
            worktrees.trees[0].branch = Some("new-branch".into());
            worktrees.trees[0].head = Some(refreshed_head.clone());
            owner.requests.slot_mut(Lane::Worktrees).dirty = false;
            owner.accept(Lane::Worktrees, Value::Worktrees(worktrees));
            owner.requests.slot_mut(Lane::Changes).dirty = false;
            owner.accept(
                Lane::Changes,
                Value::Changes(vec![], None, owner.index_revision),
            );
        });
        settle(&mut rt);
        assert!(rt.find("git-commit-amend").is_some());
        click(&mut rt, "git-commit");
        let req = http.accept().await;
        assert!(
            req.header
                .contains(&format!("/git-commit-amend/{refreshed_head} HTTP/"))
        );
        assert_eq!(
            req.body,
            serde_json::json!({"message": "reworded commit", "reference": "refs/heads/new-branch"})
        );
        req.reply(
            200,
            serde_json::json!({"ok": true, "commitSha": "c".repeat(40)}),
        )
        .await;
        wait(wake_rx.recv()).await.unwrap();
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert!(!owner.changes.amend);
            assert!(owner.changes.draft.text.is_empty());
            assert!(owner.changes.amend_head_message.is_none());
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

/// Real product-limit test (8 192 rows complete vs 8 192 rows with truncation headers representing
/// 8 193+ repository entries) over both direct and saved-server relay bases, distinct from the
/// reduced 1-row truncation test in `discard_amend_tests.rs`.
#[test]
fn git_ui_real_8192_limit_truncation_blocks_commit_amend_stage_and_discard_direct_and_saved() {
    let mut payload = String::with_capacity(8192 * 96 + 2);
    payload.push('[');
    for i in 0..8192 {
        if i != 0 {
            payload.push(',');
        }
        use std::fmt::Write as _;
        let _ = write!(
            payload,
            r#"{{"path":"f{i:04}.txt","stagedStatus":"added","stagedAdditions":1,"stagedDeletions":0}}"#
        );
    }
    payload.push(']');
    let body = payload.into_bytes();

    crate::platform::block_on(async move {
        let head = "a".repeat(40);
        for saved_relay in [false, true] {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            if saved_relay {
                backend.base = format!("{}api/backends/build/", backend.base);
            }
            let expected_path = if saved_relay {
                "GET /api/backends/build/api/workspaces/owned/worktrees/root/git-status?hideWhitespace=1 "
            } else {
                "GET /api/workspaces/owned/worktrees/root/git-status?hideWhitespace=1 "
            };
            let (wake, ready) = codenomad_client::bounded(4);
            let mut state = make_state(
                backend,
                std::sync::Arc::new(move || {
                    let _ = wake.try_send(());
                }),
                Some(head.clone()),
                vec![modified("seed.rs", true, false)],
                vec![Commit {
                    id: head.clone(),
                    subject: "initial".into(),
                    author: "Dev".into(),
                    date: "2026-11-29T00:00:00Z".into(),
                    refs: "HEAD -> main".into(),
                }],
            );
            let ui = state.git.owner.as_mut().unwrap();
            ui.changes.draft = TextEdit::new("release all 8192");

            // 1. Real 8 192 complete inventory authorizes commit, amend, staging and discard.
            ui.invalidate_index();
            ui.demand();
            let req = http.accept().await;
            assert!(req.header.starts_with(expected_path), "{}", req.header);
            req.send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                ),
                &body,
            )
            .await;
            wait(ready.recv()).await.unwrap();
            assert!(ui.poll_results());
            assert!(!ui.changes.truncated);
            assert_eq!(ui.changes.section(Section::Staged).count(), 8192);
            assert!(ui.can_change_index());
            assert!(ui.can_commit());
            assert!(ui.can_amend());

            // Enable amend and open a discard confirmation before status becomes truncated.
            ui.toggle_amend();
            assert!(ui.changes.amend);
            let first = Id {
                section: Section::Staged,
                path: "f0000.txt".into(),
            };
            ui.request_discard(&first, None);
            assert!(ui.pending_discard_valid());

            // 2. Truncated 8 192-row inventory (8 193+ repo entries) blocks every index/commit/amend/discard mutation.
            ui.invalidate_index();
            ui.demand();
            let req = http.accept().await;
            assert!(req.header.starts_with(expected_path), "{}", req.header);
            req.send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     x-codenomad-git-status-truncated: 1\r\nx-codenomad-git-status-limit: 8192\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                ),
                &body,
            )
            .await;
            wait(ready.recv()).await.unwrap();
            assert!(ui.poll_results());
            assert!(ui.changes.truncated);
            assert!(ui.pending_discard.is_none());
            assert!(!ui.can_change_index());
            assert!(!ui.can_commit());
            assert!(!ui.can_amend());
            assert!(!ui.pending_discard_valid());

            // Attempt amend commit, global commit, re-enabling amend, unstage and discard: none may dispatch a mutation.
            ui.commit(Some((&head, "main")));
            assert_eq!(ui.requests.mutation, None);
            ui.toggle_amend();
            assert!(!ui.changes.amend);
            ui.toggle_amend();
            assert!(!ui.changes.amend);
            ui.commit(None);
            assert_eq!(ui.requests.mutation, None);
            ui.move_paths(&first, None);
            assert_eq!(ui.requests.mutation, None);
            ui.request_discard(&first, None);
            assert!(ui.pending_discard.is_none());
            ui.confirm_discard();
            assert_eq!(ui.requests.mutation, None);

            // 3. Recovery to complete 8 192-row inventory restores safe commit & index actions.
            ui.invalidate_index();
            ui.demand();
            let req = http.accept().await;
            assert!(req.header.starts_with(expected_path), "{}", req.header);
            req.send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                ),
                &body,
            )
            .await;
            wait(ready.recv()).await.unwrap();
            assert!(ui.poll_results());
            assert!(!ui.changes.truncated);
            assert!(ui.can_change_index());
            assert!(ui.can_commit());
            assert!(ui.can_amend());
        }
    });
}
