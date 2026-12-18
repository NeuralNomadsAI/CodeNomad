use super::*;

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
