use super::super::{discard_amend_tests::*, *};
use crate::files::test_http::{Http, wait};
use codenomad_client::git::Commit;
use rune::{Env, Runtime};

#[test]
fn unstage_head_conflict_marks_worktrees_dirty_and_clears_amend_prefill() {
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
                subject: "initial subject".into(),
                author: "Dev".into(),
                date: "2026-12-15T00:00:00Z".into(),
                refs: "HEAD -> main".into(),
            }],
        );
        let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            owner.changes.amend = true;
            owner.changes.amend_prefilled = Some("initial subject".into());
            owner.changes.amend_head_message = Some((head.clone(), "initial subject".into()));
            owner.requests.slot_mut(Lane::Worktrees).dirty = false;
            owner.move_paths(
                &Id {
                    section: Section::Staged,
                    path: "src/lib.rs".into(),
                },
                None,
            );
        });
        let req = http.accept().await;
        assert!(
            req.header.starts_with("POST ") && req.header.contains("/git-unstage HTTP/"),
            "expected POST git-unstage, got {}",
            req.header
        );
        req.reply(409, serde_json::json!({"code": "git_head_changed"}))
            .await;
        wait(wake_rx.recv()).await.unwrap();

        rt.update(|s, _| {
            let owner = s.git.owner.as_mut().unwrap();
            assert!(owner.poll_results());
            assert!(
                owner.requests.slot(Lane::Worktrees).dirty,
                "unstage git_head_changed must mark Lane::Worktrees dirty"
            );
            assert_eq!(
                owner.changes.amend_prefilled, None,
                "unstage git_head_changed must clear stale amend prefill"
            );
            assert_eq!(
                owner.mutation_message,
                Some((false, GitMessage::Key("gitPanel.error.worktreeChanged")))
            );
        });
    });
}

#[test]
fn worktree_removal_during_pending_discard_dismisses_modal_and_falls_back_to_session_checkout() {
    let head = "c".repeat(40);
    let mut state = make_state(
        dummy_backend(),
        std::sync::Arc::new(|| {}),
        Some(head.clone()),
        vec![modified("src/lib.rs", false, true)],
        vec![],
    );
    {
        let owner = state.git.owner.as_mut().unwrap();
        owner.session_slug = "root".into();
        owner.slug = "linked".into();
        owner.accept(
            Lane::Worktrees,
            Value::Worktrees(Worktrees {
                repository: Repository::Git,
                default_directory: None,
                non_removable: Default::default(),
                trees: vec![
                    Worktree {
                        slug: "root".into(),
                        label: None,
                        directory: "D:/repo".into(),
                        service_directory: None,
                        branch: Some("main".into()),
                        head: Some(head.clone()),
                        missing: false,
                    },
                    Worktree {
                        slug: "linked".into(),
                        label: None,
                        directory: "D:/repo-linked".into(),
                        service_directory: None,
                        branch: Some("linked".into()),
                        head: Some(head.clone()),
                        missing: false,
                    },
                ],
            }),
        );
        owner.accept(
            Lane::Changes,
            Value::Changes(
                vec![modified("src/lib.rs", false, true)],
                None,
                owner.index_revision,
            ),
        );
    }
    let mut rt = Runtime::new(state, render_panel, (420.0, 640.0), Env::new(true, 1.0));
    settle(&mut rt);

    // Open discard modal on the linked worktree.
    click(&mut rt, "git-row-unstaged:discard:src/lib.rs");
    rt.update(|s, _| {
        assert!(s.git.owner.as_ref().unwrap().pending_discard.is_some());
    });

    // C08 worktree inventory update removes the linked worktree while discard confirmation is open.
    rt.update(|s, _| {
        let owner = s.git.owner.as_mut().unwrap();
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
                    head: Some(head.clone()),
                    missing: false,
                }],
            }),
        );
        assert!(
            owner.pending_discard.is_none(),
            "removing active linked worktree must dismiss pending discard modal"
        );
        assert_eq!(
            owner.slug, "root",
            "removing active linked worktree must fall back to session checkout"
        );
        assert!(owner.requests.mutation.is_none());
    });
}
