use super::super::lookup::{Read, Reply};
use super::*;
use crate::composer::draft::Attachment;
use codenomad_client::{Receiver, files::EntryKind, prompt::Delivery};

fn send_runtime() -> (Runtime<State>, Receiver<crate::transport::Command>) {
    let mut rt = runtime();
    let (cmd_tx, cmd_rx) = bounded(2);
    rt.state.commands = Some(cmd_tx);
    (rt, cmd_rx)
}

fn seed_files(rt: &mut Runtime<State>, directory: Option<&str>, entries: &[(&str, EntryKind)]) {
    let dir = directory.map(str::to_owned);
    let items: Vec<_> = entries
        .iter()
        .map(|(path, kind)| {
            Item::File(ProjectMatch {
                path: (*path).into(),
                kind: *kind,
            })
        })
        .collect();
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.mentions.directory = dir;
        picker.mentions.file_read = None;
        picker.mentions.files = items;
        picker.refresh_entries();
    });
    rt.frame(0.0);
    rt.frame(0.0);
}

#[test]
fn disambiguates_literal_hash_names_and_keeps_tab_shift_enter_text_agents_skills_read_free() {
    // 1. Exact literal match `dir/foo#7` appears first; ranged `dir/foo#7#7` appears second.
    crate::strings::with_locale("en", || {
        let mut rt = runtime();
        rt.paste("@foo#7");
        rt.frame(0.0);
        seed_files(&mut rt, Some("/project"), &[("dir/foo#7", EntryKind::File)]);
        assert_eq!(rt.state.composer.picker.entries.len(), 2);
        assert!(matches!(
            &rt.state.composer.picker.entries[0],
            Item::File(file) if file.path == "dir/foo#7"
        ));
        assert!(matches!(
            &rt.state.composer.picker.entries[1],
            Item::FileRange(file, range) if file.path == "dir/foo#7" && range.start == 7 && range.end == 7
        ));
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("dir/foo#7"), "literal row missing: {tree}");
        assert!(
            tree.contains("dir/foo#7 · line 7"),
            "ranged row missing: {tree}"
        );
        // Choosing row 0 attaches the real literal file without any `?start=` query.
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(rt.state.draft.text, "@./dir/foo#7 ");
        assert_eq!(
            rt.state.composer.draft.attachments,
            vec![Attachment::Project {
                name: "foo#7".into(),
                path: "./dir/foo#7".into(),
                uri: "file:///project/dir/foo%237".into(),
                directory: false,
            }]
        );
    });

    // 2. Substring-only match `dir/foo#70.rs` puts the ranged entry first and keeps literal second.
    let mut rt = runtime();
    rt.paste("@foo#7");
    rt.frame(0.0);
    seed_files(
        &mut rt,
        Some("/project"),
        &[("dir/foo#70.rs", EntryKind::File)],
    );
    assert_eq!(rt.state.composer.picker.entries.len(), 2);
    assert!(matches!(
        &rt.state.composer.picker.entries[0],
        Item::FileRange(file, _) if file.path == "dir/foo#70.rs"
    ));
    assert!(matches!(
        &rt.state.composer.picker.entries[1],
        Item::File(file) if file.path == "dir/foo#70.rs"
    ));

    // 3. Tab completes path + suffix without reading the file (spaces, Unicode, parens, `#`, `%`).
    let mut rt = runtime();
    let special = "notes d'été/café (v2) #1 %.txt";
    rt.paste("@caf#7-7");
    rt.frame(0.0);
    seed_files(&mut rt, Some("/project"), &[(special, EntryKind::File)]);
    press(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.draft.text, format!("@{special}#7"));
    assert!(rt.state.composer.picker.open());
    assert!(rt.state.composer.draft.attachments.is_empty());
    assert!(!rt.state.composer.device.busy());

    // 4. Shift+Enter (`Mode::Path`) attaches path + suffix only, without reading the file.
    let mut rt = runtime();
    rt.paste("@main#10-25");
    rt.frame(0.0);
    seed_files(
        &mut rt,
        Some("/project"),
        &[("src/main.rs", EntryKind::File)],
    );
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(rt.state.draft.text, "@./src/main.rs#10-25 ");
    assert_eq!(
        rt.state.composer.draft.attachments,
        vec![Attachment::Path("./src/main.rs#10-25".into())]
    );
    assert!(!rt.state.composer.device.busy());
    let (prompt, _) = rt
        .state
        .composer
        .draft
        .prepare(&rt.state.draft, "msg_path", Delivery::Steer)
        .unwrap();
    assert_eq!(prompt.text, "./src/main.rs#10-25");
    assert!(prompt.files.is_empty());

    // 5. Mode::Text (`attachments_supported == false`) inserts plain text + suffix without reading.
    let mut rt = runtime();
    rt.state.composer.picker.set_attachments_supported(false);
    rt.paste("@main#7");
    rt.frame(0.0);
    seed_files(
        &mut rt,
        Some("/project"),
        &[("src/main.rs", EntryKind::File)],
    );
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "./src/main.rs#7 ");
    assert!(rt.state.composer.draft.attachments.is_empty());

    // 6. Invalid ranges, directories, agents/skills, and unselected/pasted tokens never attach.
    for typed in [
        "@src/main.rs#",
        "@src/main.rs#0",
        "@src/main.rs#07",
        "@src/main.rs#0-5",
        "@src/main.rs#10-5",
        "@src/main.rs#10-",
        "@src/main.rs#-5",
        "@src/main.rs#4294967296",
        "@src/#10-25",
        "@.#10",
    ] {
        let mut rt = runtime();
        rt.paste(typed);
        rt.frame(0.0);
        seed_files(
            &mut rt,
            Some("/project"),
            &[
                ("src/main.rs", EntryKind::File),
                ("src", EntryKind::Directory),
            ],
        );
        assert!(
            rt.state.composer.picker.entries.is_empty(),
            "{typed} must not offer fallback entries"
        );
    }

    let mut rt = runtime();
    rt.paste("@reviewer#10");
    rt.frame(0.0);
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.mentions.catalog.push(Item::Agent(named("reviewer")));
        picker.mentions.catalog.push(Item::Skill(named("reviewer")));
        picker.refresh_entries();
    });
    assert!(rt.state.composer.picker.entries.is_empty());

    let mut rt = runtime();
    rt.update(|s, _| {
        s.draft = TextEdit::new("See @src/main.rs#10-25 and ");
        s.draft.set_caret(s.draft.text.len());
        crate::composer::literal::paste(&mut s.draft, "@./src/main.rs#7");
    });
    let (prompt, _) = rt
        .state
        .composer
        .draft
        .prepare(&rt.state.draft, "msg_plain", Delivery::Steer)
        .unwrap();
    assert_eq!(prompt.text, "See @src/main.rs#10-25 and @./src/main.rs#7");
    assert!(prompt.files.is_empty());
}

#[test]
fn disambiguates_foo_and_foo_hash_7_together_and_blocks_send_while_loading_or_errored() {
    crate::strings::with_locale("en", || {
        // Both `dir/foo` and `dir/foo#7` match `@foo#7`: visual, accessible, and keyboard
        // announcement labels must distinguish line 7 of `dir/foo` from literal `dir/foo#7`.
        let mut rt = runtime();
        rt.paste("@foo#7");
        rt.frame(0.0);
        seed_files(
            &mut rt,
            Some("/project"),
            &[("dir/foo", EntryKind::File), ("dir/foo#7", EntryKind::File)],
        );
        let labels: Vec<String> = rt
            .state
            .composer
            .picker
            .entries
            .iter()
            .map(|item| item.display_label().into_owned())
            .collect();
        assert_eq!(
            labels,
            vec![
                "dir/foo · line 7".to_owned(),
                "dir/foo#7".to_owned(),
                "dir/foo#7 · line 7".to_owned(),
            ]
        );
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("dir/foo · line 7"), "{tree}");
        assert!(tree.contains("dir/foo#7"), "{tree}");
        assert!(tree.contains("dir/foo#7 · line 7"), "{tree}");
        assert!(tree.contains("foo · line 7"), "{tree}");

        // Filenames containing literal `{start}` / `{end}` stay distinct from `7` / `10-25`.
        let mut rt = runtime();
        rt.paste("@guide#7");
        rt.frame(0.0);
        seed_files(
            &mut rt,
            Some("/project"),
            &[
                ("dir/guide-{start}.rs", EntryKind::File),
                ("dir/guide-7.rs", EntryKind::File),
            ],
        );
        let labels: Vec<String> = rt
            .state
            .composer
            .picker
            .entries
            .iter()
            .map(|item| item.display_label().into_owned())
            .collect();
        assert_eq!(
            labels,
            vec![
                "dir/guide-{start}.rs · line 7".to_owned(),
                "dir/guide-7.rs · line 7".to_owned(),
            ]
        );
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("dir/guide-{start}.rs · line 7"), "{tree}");
        assert!(tree.contains("dir/guide-7.rs · line 7"), "{tree}");

        // Multi-line span separates lines clearly from the path too.
        let mut rt = runtime();
        rt.paste("@foo#10-25");
        rt.frame(0.0);
        seed_files(
            &mut rt,
            Some("/project"),
            &[
                ("dir/foo", EntryKind::File),
                ("dir/foo#10-25", EntryKind::File),
            ],
        );
        let labels: Vec<String> = rt
            .state
            .composer
            .picker
            .entries
            .iter()
            .map(|item| item.display_label().into_owned())
            .collect();
        assert_eq!(
            labels,
            vec![
                "dir/foo · lines 10 to 25".to_owned(),
                "dir/foo#10-25".to_owned(),
                "dir/foo#10-25 · lines 10 to 25".to_owned(),
            ]
        );
    });

    // While a range search is in flight or errored with no entries, Enter/Send must never
    // send globally; Escape still closes the picker cleanly.
    let (mut rt, cmd_rx) = send_runtime();
    rt.paste("@foo#7");
    rt.frame(0.0);
    let (out, _keep_cancel) = {
        let (cancel, _cancelled) = bounded(1);
        let (out, replies) = bounded(1);
        rt.update(|s, _| {
            let picker = &mut s.composer.picker;
            picker.mentions.files.clear();
            picker.mentions.file_read = Some(Read {
                _cancel: cancel,
                replies,
            });
            picker.refresh_entries();
        });
        (out, _cancelled)
    };
    assert!(rt.state.composer.picker.entries.is_empty());
    assert!(rt.state.composer.picker.loading());
    assert!(rt.state.composer.picker.blocks_send());
    assert!(!crate::composer::can_send(&rt.state));
    press(&mut rt, Key::Enter, Mods::default());
    assert!(cmd_rx.try_recv().is_err());
    assert!(rt.state.composer.picker.open());

    // Deliver search error with empty results: still blocks global send until Escape.
    out.try_send(Reply {
        directory: "/project".into(),
        items: Vec::new(),
        error: true,
    })
    .ok()
    .unwrap();
    rt.frame(0.0);
    assert!(rt.state.composer.picker.entries.is_empty());
    assert!(rt.state.composer.picker.error());
    assert!(rt.state.composer.picker.blocks_send());
    assert!(!crate::composer::can_send(&rt.state));
    press(&mut rt, Key::Enter, Mods::default());
    assert!(cmd_rx.try_recv().is_err());
    assert!(rt.state.composer.picker.open());

    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.composer.picker.open());
    assert!(!rt.state.composer.picker.blocks_send());

    // Invalid or unmatched range intents (`#10-5`, `#0`, `#`, `#10-25`) never send raw text
    // via Enter or the Send button while the picker is open; Escape exits cleanly, and plain
    // non-range mentions keep normal send behavior.
    for typed in [
        "@src/main.rs#10-5",
        "@src/main.rs#0",
        "@src/main.rs#",
        "@src/main.rs#10-25",
    ] {
        let (mut rt, cmd_rx) = send_runtime();
        rt.paste(typed);
        rt.frame(0.0);
        seed_files(&mut rt, Some("/project"), &[]);
        assert!(rt.state.composer.picker.open(), "{typed}");
        assert!(rt.state.composer.picker.entries.is_empty(), "{typed}");
        assert!(rt.state.composer.picker.blocks_send(), "{typed}");
        assert!(!crate::composer::can_send(&rt.state), "{typed}");
        press(&mut rt, Key::Enter, Mods::default());
        assert!(cmd_rx.try_recv().is_err(), "{typed} must not send on Enter");
        assert!(rt.state.composer.picker.open(), "{typed}");
        press(&mut rt, Key::Escape, Mods::default());
        assert!(!rt.state.composer.picker.open(), "{typed}");
        assert!(!rt.state.composer.picker.blocks_send(), "{typed}");
    }

    let (mut rt, _cmd_rx) = send_runtime();
    rt.paste("@plain-miss");
    rt.frame(0.0);
    seed_files(&mut rt, Some("/project"), &[]);
    assert!(rt.state.composer.picker.open());
    assert!(rt.state.composer.picker.entries.is_empty());
    assert!(!rt.state.composer.picker.blocks_send());
    assert!(crate::composer::can_send(&rt.state));

    // Escape and `State::renew_scope` cancel an in-flight range snapshot immediately on all
    // targets (including Web).
    let (mut rt, _cmd_rx) = send_runtime();
    rt.paste("@main#1");
    rt.frame(0.0);
    rt.update(|s, _| {
        s.composer.picker.close(&s.draft.text);
        crate::composer::line_snapshot::seed_pending_for_test(s);
    });
    assert!(rt.state.composer.device.busy());
    assert!(!crate::composer::can_send(&rt.state));
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.composer.device.busy());
    assert!(rt.state.draft.focused);

    rt.update(|s, _| crate::composer::line_snapshot::seed_pending_for_test(s));
    assert!(rt.state.composer.device.has_range_snapshot());
    #[cfg(not(target_arch = "wasm32"))]
    {
        rt.state.composer.device.cancel_clipboard();
        assert!(rt.state.composer.device.has_range_snapshot());
    }
    rt.state.renew_scope();
    assert!(!rt.state.composer.device.has_range_snapshot());
    assert!(!rt.state.composer.device.busy());
}

#[cfg(not(target_arch = "wasm32"))]
mod snapshot_tests {
    use super::*;
    use crate::composer::draft_storage::SavedParts;
    use crate::transport::{Command, PromptOutcome};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use codenomad_client::git::{Repository, Worktree, Worktrees};
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex, mpsc},
        thread,
        time::{Duration, Instant},
    };

    fn snapshot_runtime(base: &str, session_dir: &str) -> Runtime<State> {
        let mut rt = runtime();
        rt.poll = Some(|s, _, tx| {
            s.composer.picker.poll(&s.reads, &s.wake, tx) | crate::composer::device::poll(s, tx)
        });
        let mut backend = Backend::unauthenticated(base).unwrap();
        backend.workspace = "ws_1".into();
        backend.session = "ses_1".into();
        backend.session_directory = Some(session_dir.into());
        rt.update(|s, _| {
            s.composer.picker.bind(backend);
            s.composer.picker.set_attachments_supported(true);
        });
        rt.frame(0.0);
        rt
    }

    fn wait_until(rt: &mut Runtime<State>, mut pred: impl FnMut(&State) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            rt.frame(0.02);
            if pred(&rt.state) {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        panic!("timed out waiting for line snapshot state");
    }

    fn preview_json(path: &str, bytes: &[u8]) -> String {
        serde_json::json!({
            "workspaceId": "ws_1",
            "relativePath": path,
            "contents": STANDARD.encode(bytes),
            "encoding": "base64",
            "version": "v1",
        })
        .to_string()
    }

    fn worktree(slug: &str, dir: &str, svc: &str, missing: bool) -> Worktree {
        Worktree {
            slug: slug.into(),
            label: None,
            directory: dir.into(),
            service_directory: Some(svc.into()),
            branch: None,
            head: None,
            missing,
        }
    }

    #[test]
    fn ranged_activation_reads_preview_slices_lines_and_encodes_raw_base64_via_keyboard_and_pointer()
     {
        for (typed, expected_suffix, expected_bytes, use_pointer) in [
            ("@main#2", "#2", b"two".as_slice(), false),
            ("@main#2-2", "#2", b"two".as_slice(), false),
            ("@main#2-3", "#2-3", b"two\r\nthree".as_slice(), false),
            ("@main#2-3", "#2-3", b"two\r\nthree".as_slice(), true),
        ] {
            let seen = Arc::new(Mutex::new(Vec::<String>::new()));
            let body = Arc::new(Mutex::new(b"one\r\ntwo\r\nthree\r\nfour\r\n".to_vec()));
            let log = Arc::clone(&seen);
            let file_bytes = Arc::clone(&body);
            let mock = crate::composer::mock_http::spawn_mock(move |request, _| {
                log.lock().unwrap().push(request.to_owned());
                if request.contains("/instance/api/session/") {
                    (
                        200,
                        r#"{"data":{"id":"ses_1","location":{"directory":"/project"}}}"#.into(),
                    )
                } else if request.contains("/instance/api/agent")
                    || request.contains("/instance/api/skill")
                {
                    (
                        200,
                        r#"{"location":{"directory":"/project"},"data":[]}"#.into(),
                    )
                } else if request.contains("/files/search") {
                    (
                        200,
                        r#"[{"path":"src/main.rs","type":"file"},{"path":"src","type":"directory"}]"#
                            .into(),
                    )
                } else if request.contains("/files/preview") {
                    (
                        200,
                        preview_json("src/main.rs", &file_bytes.lock().unwrap()),
                    )
                } else {
                    (404, "{}".into())
                }
            });

            let mut rt = snapshot_runtime(&mock.base, "/project");
            rt.paste(typed);
            wait_until(&mut rt, |s| {
                !s.composer.picker.loading() && !s.composer.picker.entries.is_empty()
            });
            // Typing must search path only and must never pre-read `/files/preview`.
            {
                let requests = seen.lock().unwrap();
                assert!(
                    requests
                        .iter()
                        .any(|r| r.contains("/files/search") && r.contains("q=main")),
                    "expected path-only search: {requests:?}"
                );
                assert!(
                    requests.iter().all(|r| !r.contains("/files/preview")),
                    "preview must only run on activation: {requests:?}"
                );
            }

            if use_pointer {
                let (x, y) = rt.find(&item_key(0)).expect("picker ranged row");
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.0);
            } else {
                press(&mut rt, Key::Enter, Mods::default());
            }
            wait_until(&mut rt, |s| {
                !s.composer.device.busy() && !s.composer.draft.attachments.is_empty()
            });

            // Later disk mutation must not alter the captured snapshot.
            *body.lock().unwrap() = b"mutated\ncontent\n".to_vec();

            let expected_name = format!("src/main.rs{expected_suffix}");
            let expected_token = format!("[./{expected_name}]");
            assert_eq!(rt.state.draft.text, format!("{expected_token} "));
            assert_eq!(
                rt.state.composer.draft.attachments,
                vec![Attachment::Device {
                    name: expected_name.clone(),
                    mime: "text/plain".into(),
                    bytes: Arc::from(expected_bytes),
                    token: Some(expected_token.clone()),
                }]
            );
            let (prompt, _) = rt
                .state
                .composer
                .draft
                .prepare(&rt.state.draft, "msg_snap", Delivery::Steer)
                .unwrap();
            assert_eq!(prompt.text, expected_token);
            assert_eq!(prompt.files.len(), 1);
            assert_eq!(
                prompt.files[0].name.as_deref(),
                Some(expected_name.as_str())
            );
            let payload = prompt.files[0]
                .uri
                .strip_prefix("data:text/plain;base64,")
                .expect("ranged snapshot must serialize as data:text/plain;base64");
            let decoded = STANDARD.decode(payload).expect("valid base64");
            assert_eq!(
                decoded.as_slice(),
                expected_bytes,
                "final attachment must contain only the chosen lines with no external markers"
            );
        }
    }

    #[test]
    fn service_to_host_directory_mapping_uses_owned_inventory_and_refuses_missing_or_unowned() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&seen);
        let mock = crate::composer::mock_http::spawn_mock(move |request, _| {
            log.lock().unwrap().push(request.to_owned());
            if request.contains("/files/preview") {
                (200, preview_json("src/lib.rs", b"alpha\nbeta\n"))
            } else {
                (200, "[]".into())
            }
        });

        let mut rt = snapshot_runtime(&mock.base, "/mnt/d/repo-wt1");
        let backend = rt.state.composer.picker.backend().unwrap().clone();
        rt.update(|s, _| {
            crate::git::connected_placed(s, &backend, "wt-1");
            crate::git::fixture_inventory(
                s,
                Worktrees {
                    repository: Repository::Git,
                    trees: vec![
                        worktree("root", "D:/repo", "/mnt/d/repo", false),
                        worktree("wt-1", "D:/repo-wt1", "/mnt/d/repo-wt1", false),
                    ],
                    default_directory: Some("D:/repo".into()),
                    non_removable: Default::default(),
                },
            );
        });
        rt.paste("@lib#2");
        rt.frame(0.0);
        seed_files(
            &mut rt,
            Some("/mnt/d/repo-wt1"),
            &[("src/lib.rs", EntryKind::File)],
        );
        press(&mut rt, Key::Enter, Mods::default());
        wait_until(&mut rt, |s| {
            !s.composer.device.busy() && !s.composer.draft.attachments.is_empty()
        });
        {
            let requests = seen.lock().unwrap();
            let preview = requests
                .iter()
                .find(|r| r.contains("/files/preview"))
                .expect("preview request");
            assert!(
                preview.contains("directory=D%3A%2Frepo-wt1"),
                "must map service_directory to host directory: {preview}"
            );
            assert!(
                !preview.contains("D%3A%2Frepo ")
                    && !preview.contains("D%3A%2Frepo&")
                    && !preview.contains("%2Fmnt%2Fd")
            );
        }

        // Missing worktree must fail immediately with zero preview request and zero fallback to root.
        seen.lock().unwrap().clear();
        let mut rt = snapshot_runtime(&mock.base, "/mnt/d/repo-wt1");
        let backend = rt.state.composer.picker.backend().unwrap().clone();
        rt.update(|s, _| {
            crate::git::connected_placed(s, &backend, "wt-1");
            crate::git::fixture_inventory(
                s,
                Worktrees {
                    repository: Repository::Git,
                    trees: vec![
                        worktree("root", "D:/repo", "/mnt/d/repo", false),
                        worktree("wt-1", "D:/repo-wt1", "/mnt/d/repo-wt1", true),
                    ],
                    default_directory: Some("D:/repo".into()),
                    non_removable: Default::default(),
                },
            );
        });
        rt.paste("@lib#2");
        rt.frame(0.0);
        seed_files(
            &mut rt,
            Some("/mnt/d/repo-wt1"),
            &[("src/lib.rs", EntryKind::File)],
        );
        press(&mut rt, Key::Enter, Mods::default());
        assert!(!rt.state.composer.device.busy());
        assert!(rt.state.composer.draft.attachments.is_empty());
        assert!(rt.state.composer.device.notice.is_some());
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .all(|r| !r.contains("/files/preview"))
        );
    }

    #[test]
    fn refuses_binary_nul_out_of_range_empty_too_large_and_unreadable_without_attaching() {
        for (path, typed, status, payload) in [
            (
                "img.png",
                "@img#1",
                200u16,
                Some(b"\x89PNG\r\n\x1a\n".as_slice()),
            ),
            ("nul.txt", "@nul#1", 200, Some(b"ok\0bad\n".as_slice())),
            ("short.rs", "@short#2-3", 200, Some(b"a\nb\n".as_slice())),
            ("blank.rs", "@blank#2", 200, Some(b"a\n\nc\n".as_slice())),
            ("empty.rs", "@empty#1", 200, Some(b"".as_slice())),
            ("big.log", "@big#1", 413, None),
            ("secret.txt", "@secret#1", 403, None),
            ("gone.rs", "@gone#1", 404, None),
        ] {
            let owned_path = path.to_owned();
            let owned_bytes = payload.map(|b| b.to_vec());
            let mock = crate::composer::mock_http::spawn_mock(move |request, _| {
                if request.contains("/files/preview") {
                    if let Some(bytes) = &owned_bytes {
                        (status, preview_json(&owned_path, bytes))
                    } else {
                        (status, r#"{"error":"rejected"}"#.into())
                    }
                } else {
                    (200, "[]".into())
                }
            });
            let mut rt = snapshot_runtime(&mock.base, "/project");
            rt.paste(typed);
            rt.frame(0.0);
            seed_files(&mut rt, Some("/project"), &[(path, EntryKind::File)]);
            press(&mut rt, Key::Enter, Mods::default());
            wait_until(&mut rt, |s| {
                !s.composer.device.busy() && s.composer.device.notice.is_some()
            });
            assert!(
                rt.state.composer.draft.attachments.is_empty(),
                "{path} ({typed}) must not attach"
            );
            assert_eq!(
                rt.state.draft.text, typed,
                "{path} ({typed}) must keep draft intact on refusal"
            );
        }
    }

    #[test]
    fn in_flight_snapshot_locks_send_and_cancels_on_edit_escape_ime_and_scope_change() {
        for cancel_kind in ["edit", "escape", "ime", "scope"] {
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let release_rx = Arc::new(Mutex::new(release_rx));
            let (entered_tx, entered_rx) = mpsc::channel::<()>();
            let entered_tx = Arc::new(Mutex::new(entered_tx));
            let mock = crate::composer::mock_http::spawn_mock(move |request, _| {
                if request.contains("/files/preview") {
                    let _ = entered_tx.lock().unwrap().send(());
                    let _ = release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(2));
                    (200, preview_json("src/main.rs", b"one\ntwo\n"))
                } else {
                    (200, "[]".into())
                }
            });

            let mut rt = snapshot_runtime(&mock.base, "/project");
            let (cmd_tx, cmd_rx) = bounded(2);
            rt.state.commands = Some(cmd_tx);
            rt.paste("@main#1-2");
            rt.frame(0.0);
            seed_files(
                &mut rt,
                Some("/project"),
                &[("src/main.rs", EntryKind::File)],
            );
            press(&mut rt, Key::Enter, Mods::default());
            assert!(
                rt.state.composer.device.busy(),
                "{cancel_kind}: must be busy"
            );
            assert!(
                !crate::composer::can_send(&rt.state),
                "{cancel_kind}: must lock send while reading"
            );
            // Enter while busy must not send.
            press(&mut rt, Key::Enter, Mods::default());
            assert!(cmd_rx.try_recv().is_err());

            let _ = entered_rx.recv_timeout(Duration::from_secs(2));
            match cancel_kind {
                "edit" => {
                    rt.paste(" extra");
                    rt.frame(0.0);
                }
                "escape" => {
                    press(&mut rt, Key::Escape, Mods::default());
                }
                "ime" => {
                    rt.ime(rune::edit::Ime::Preedit("に".into(), None, Vec::new()));
                    rt.frame(0.0);
                }
                "scope" => {
                    rt.update(|s, _| s.renew_scope());
                    rt.frame(0.0);
                }
                _ => unreachable!(),
            }
            assert!(
                !rt.state.composer.device.busy(),
                "{cancel_kind}: cancellation must clear busy state"
            );
            let _ = release_tx.send(());
            thread::sleep(Duration::from_millis(50));
            rt.frame(0.02);
            assert!(
                rt.state.composer.draft.attachments.is_empty(),
                "{cancel_kind}: late reply must not attach"
            );
            assert!(
                rt.state.composer.device.notice.is_none(),
                "{cancel_kind}: late reply must not raise stale notice"
            );
        }
    }

    #[test]
    fn deduplicates_identical_snapshots_preserves_preexisting_text_and_recovers_draft() {
        let mock = crate::composer::mock_http::spawn_mock(|request, _| {
            if request.contains("/files/preview") {
                (200, preview_json("src/main.rs", b"one\ntwo\nthree\n"))
            } else {
                (200, "[]".into())
            }
        });

        let mut rt = snapshot_runtime(&mock.base, "/project");
        let (cmd_tx, cmd_rx) = bounded(4);
        rt.state.commands = Some(cmd_tx);
        rt.paste("Keep [./src/main.rs#2-3] and @main#2-3");
        rt.frame(0.0);
        seed_files(
            &mut rt,
            Some("/project"),
            &[("src/main.rs", EntryKind::File)],
        );
        press(&mut rt, Key::Enter, Mods::default());
        wait_until(&mut rt, |s| {
            !s.composer.device.busy() && s.composer.draft.attachments.len() == 1
        });
        assert_eq!(
            rt.state.draft.text,
            "Keep [./src/main.rs#2-3] and [./src/main.rs#2-3 #2] "
        );

        // Selecting the exact same file+range with unchanged bytes deduplicates to 1 attachment.
        rt.paste("@main#2-3");
        rt.frame(0.0);
        seed_files(
            &mut rt,
            Some("/project"),
            &[("src/main.rs", EntryKind::File)],
        );
        press(&mut rt, Key::Enter, Mods::default());
        wait_until(&mut rt, |s| {
            !s.composer.device.busy()
                && s.draft
                    .text
                    .ends_with("[./src/main.rs#2-3 #2] [./src/main.rs#2-3 #2] ")
        });
        assert_eq!(rt.state.composer.draft.attachments.len(), 1);

        // SavedParts + blob digest round-trip preserves the snapshot attachment.
        let saved = SavedParts::capture(&rt.state.composer.draft, false, &rt.state.draft).unwrap();
        assert!(saved.valid());
        let blobs: HashMap<_, _> = saved
            .blobs()
            .filter_map(|blob| Some((blob.digest.clone(), blob.bytes.clone()?)))
            .collect();
        let mut decoded = SavedParts::decode(&saved.encode()).unwrap();
        assert!(decoded.valid());
        decoded.set_blob_bytes(|digest| blobs.get(digest).cloned());
        let (restored, missing) = decoded.restore();
        assert!(!missing);
        assert_eq!(restored.attachments, rt.state.composer.draft.attachments);

        // Rejected and Unconfirmed sends restore both text and snapshot attachment.
        for outcome in [PromptOutcome::Rejected, PromptOutcome::Unconfirmed] {
            rt.update(|s, tx| crate::composer::send(s, tx, false));
            let Command::Prompt(prompt) = cmd_rx.try_recv().unwrap() else {
                panic!("expected prompt");
            };
            assert_eq!(prompt.files.len(), 1);
            let id = prompt.id.clone().unwrap();
            crate::composer::acknowledge(&mut rt.state, &id, outcome);
            assert_eq!(rt.state.composer.draft.attachments.len(), 1);
        }

        // Removing the chip removes only its disambiguated markers, keeping pre-existing text intact.
        rt.update(|s, _| s.composer.draft.remove(&mut s.draft, 0));
        assert!(rt.state.composer.draft.attachments.is_empty());
        assert_eq!(rt.state.draft.text, "Keep [./src/main.rs#2-3] and   ");
    }

    #[test]
    fn foo_and_foo_hash_7_together_selects_intended_target_and_rejects_git_segments() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&seen);
        let mock = crate::composer::mock_http::spawn_mock(move |request, _| {
            log.lock().unwrap().push(request.to_owned());
            if request.contains("/files/preview") {
                if request.contains("dir%2Ffoo%237") {
                    (200, preview_json("dir/foo#7", b"WHOLE_LITERAL_FILE\n"))
                } else {
                    (
                        200,
                        preview_json("dir/foo", b"l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\n"),
                    )
                }
            } else {
                (200, "[]".into())
            }
        });

        // Choosing row 0 (`dir/foo · line 7`) by keyboard or pointer snapshots only line 7 of `dir/foo`.
        for use_pointer in [false, true] {
            let mut rt = snapshot_runtime(&mock.base, "/project");
            rt.paste("@foo#7");
            rt.frame(0.0);
            seed_files(
                &mut rt,
                Some("/project"),
                &[("dir/foo", EntryKind::File), ("dir/foo#7", EntryKind::File)],
            );
            if use_pointer {
                let (x, y) = rt.find(&item_key(0)).expect("ranged row");
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.0);
            } else {
                press(&mut rt, Key::Enter, Mods::default());
            }
            wait_until(&mut rt, |s| {
                !s.composer.device.busy() && !s.composer.draft.attachments.is_empty()
            });
            let (prompt, _) = rt
                .state
                .composer
                .draft
                .prepare(&rt.state.draft, "msg_disambig", Delivery::Steer)
                .unwrap();
            assert_eq!(prompt.files.len(), 1);
            assert_eq!(prompt.files[0].name.as_deref(), Some("dir/foo#7"));
            let payload = prompt.files[0]
                .uri
                .strip_prefix("data:text/plain;base64,")
                .expect("ranged snapshot URI");
            assert_eq!(STANDARD.decode(payload).unwrap(), b"l7");
        }

        // Navigating to row 1 (`dir/foo#7`) attaches the literal file without calling `/files/preview`.
        seen.lock().unwrap().clear();
        let mut rt = snapshot_runtime(&mock.base, "/project");
        rt.paste("@foo#7");
        rt.frame(0.0);
        seed_files(
            &mut rt,
            Some("/project"),
            &[("dir/foo", EntryKind::File), ("dir/foo#7", EntryKind::File)],
        );
        press(&mut rt, Key::Down, Mods::default());
        press(&mut rt, Key::Enter, Mods::default());
        assert!(!rt.state.composer.device.busy());
        assert_eq!(
            rt.state.composer.draft.attachments,
            vec![Attachment::Project {
                name: "foo#7".into(),
                path: "./dir/foo#7".into(),
                uri: "file:///project/dir/foo%237".into(),
                directory: false,
            }]
        );
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .all(|r| !r.contains("/files/preview"))
        );

        // Protected `.git` segments must fail before issuing any `/files/preview` request.
        for protected in [".git/config", "sub/.git/HEAD"] {
            seen.lock().unwrap().clear();
            let mut rt = snapshot_runtime(&mock.base, "/project");
            rt.paste("@git#1");
            rt.frame(0.0);
            seed_files(&mut rt, Some("/project"), &[(protected, EntryKind::File)]);
            press(&mut rt, Key::Enter, Mods::default());
            assert!(!rt.state.composer.device.busy());
            assert!(rt.state.composer.draft.attachments.is_empty());
            assert!(rt.state.composer.device.notice.is_some());
            assert!(
                seen.lock()
                    .unwrap()
                    .iter()
                    .all(|r| !r.contains("/files/preview")),
                "{protected} must never trigger /files/preview"
            );
        }
    }
}
