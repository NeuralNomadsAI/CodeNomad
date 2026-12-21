use super::super::lookup::{Read, Reply};
use super::*;
use crate::composer::draft::Attachment;
use codenomad_client::files::EntryKind;

#[test]
fn attachment_support_follows_the_window_marker() {
    let mut rt = runtime();
    let (events, incoming) = bounded(1);
    rt.state.incoming = Some(incoming);
    for supported in [false, true] {
        let mut window = serde_json::json!({"status":"window","messages":[],"latest":true});
        if supported {
            window["userFiles"] = serde_json::json!("reference-v1");
        }
        events
            .try_send(crate::transport::Event::Sync(
                crate::history::decode(window).unwrap(),
            ))
            .unwrap();
        rt.update(|s, _| {
            crate::poll_chat(s, 1);
            s.draft.clear();
            s.composer.picker.reset();
        });
        rt.frame(0.0);
        assert_eq!(rt.state.composer.picker.attachments_supported(), supported);
        let (x, y) = rt.find("composer").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        rt.paste("@ref");
        rt.frame(0.0);
        rt.update(|s, _| {
            let picker = &mut s.composer.picker;
            picker.mentions.directory = Some("/project".into());
            picker.mentions.files.push(Item::File(ProjectMatch {
                path: "ref.txt".into(),
                kind: EntryKind::File,
            }));
            picker.refresh_entries();
        });
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(
            rt.state.composer.draft.attachments.len(),
            usize::from(supported)
        );
        assert_eq!(
            rt.state.draft.text,
            if supported {
                "@./ref.txt "
            } else {
                "./ref.txt "
            }
        );
    }
}

#[test]
fn tab_cannot_attach_a_sixty_fifth_part() {
    let mut rt = runtime();
    for index in 0..crate::composer::draft::MAX_PARTS {
        assert!(rt.state.composer.draft.attach(Attachment::Skill {
            id: format!("skill-{index}"),
            name: format!("Skill {index}"),
        }));
    }
    rt.paste("@review");
    rt.frame(0.0);
    rt.update(|s, _| {
        s.composer
            .picker
            .mentions
            .catalog
            .push(Item::Skill(named("review")));
        s.composer.picker.refresh_entries();
    });
    press(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.draft.text, "@review");
    assert_eq!(
        rt.state.composer.draft.attachments.len(),
        crate::composer::draft::MAX_PARTS
    );
}

#[test]
fn hidden_directory_path_keeps_its_leading_dot() {
    let mut rt = runtime();
    rt.paste("@.git");
    rt.frame(0.0);
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.mentions.files.push(Item::File(ProjectMatch {
            path: ".github".into(),
            kind: EntryKind::Directory,
        }));
        picker.refresh_entries();
    });
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    let (prompt, _) = rt
        .state
        .composer
        .draft
        .prepare(
            &rt.state.draft,
            "msg_hidden",
            codenomad_client::prompt::Delivery::Steer,
        )
        .unwrap();
    assert_eq!(prompt.text, "./.github/");
    assert!(prompt.files.is_empty());
}

#[test]
fn selected_agent_mention_skips_email_and_longer_names() {
    let mut rt = runtime();
    let prefix = "🦀 user@review @reviewer ";
    rt.paste(&format!("{prefix}@rev"));
    rt.frame(0.0);
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.mentions.catalog.push(Item::Agent(named("review")));
        picker.refresh_entries();
    });
    press(&mut rt, Key::Enter, Mods::default());
    let (prompt, _) = rt
        .state
        .composer
        .draft
        .prepare(
            &rt.state.draft,
            "msg_agent",
            codenomad_client::prompt::Delivery::Steer,
        )
        .unwrap();
    let mention = prompt.agents[0].mention.as_ref().unwrap();
    assert_eq!(mention.start, prefix.encode_utf16().count());
    assert_eq!(mention.end, prompt.text.encode_utf16().count());
}

#[test]
fn shift_enter_resolves_both_mentions_of_the_same_folder() {
    let mut rt = runtime();
    rt.paste("Voir @docs puis user@docs et @docs2 avant @doc");
    rt.frame(0.0);
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.mentions.files.push(Item::File(ProjectMatch {
            path: "docs".into(),
            kind: EntryKind::Directory,
        }));
        picker.refresh_entries();
    });
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(
        rt.state.draft.text,
        "Voir @docs puis user@docs et @docs2 avant @docs/ "
    );
    assert!(matches!(&rt.state.composer.draft.attachments[..],
        [Attachment::Path(path)] if path == "./docs"));
    let (prompt, _) = rt
        .state
        .composer
        .draft
        .prepare(
            &rt.state.draft,
            "msg_folder",
            codenomad_client::prompt::Delivery::Steer,
        )
        .unwrap();
    assert_eq!(
        prompt.text,
        "Voir ./docs puis user@docs et @docs2 avant ./docs/"
    );
    assert!(prompt.files.is_empty());
}

#[test]
fn an_incomplete_catalogue_keeps_the_last_choices_until_recovery() {
    let mut rt = runtime();
    rt.paste("@rev");
    rt.frame(0.0);
    rt.update(|s, tx| {
        let picker = &mut s.composer.picker;
        picker.mentions.catalog = vec![Item::Skill(named("review-skill"))];
        picker.refresh_entries();
        for error in [true, false] {
            let (cancel, _) = bounded(1);
            let (out, replies) = bounded(1);
            picker.mentions.catalog_read = Some(Read {
                _cancel: cancel,
                replies,
            });
            out.try_send(Reply {
                directory: "/project".into(),
                items: vec![Item::Agent(named("review-agent"))],
                error,
            })
            .ok()
            .unwrap();
            assert!(picker.poll(&s.reads, &s.wake, tx));
            assert_eq!(picker.error(), error);
            assert_eq!(
                picker.entries[0].label(),
                if error {
                    "review-skill"
                } else {
                    "review-agent"
                }
            );
        }
    });
}

#[test]
fn an_automatic_mention_target_follows_the_first_file() {
    let mut rt = runtime();
    rt.paste("@review");
    rt.frame(0.0);
    rt.update(|s, tx| {
        let picker = &mut s.composer.picker;
        picker.mentions.catalog.push(Item::Skill(named("review")));
        picker.refresh_entries();
        let (cancel, _) = bounded(1);
        let (out, replies) = bounded(1);
        picker.mentions.file_read = Some(Read {
            _cancel: cancel,
            replies,
        });
        out.try_send(Reply {
            directory: "/project".into(),
            items: vec![Item::File(ProjectMatch {
                path: "review.ts".into(),
                kind: EntryKind::File,
            })],
            error: false,
        })
        .ok()
        .unwrap();
        assert!(picker.poll(&s.reads, &s.wake, tx));
    });
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "@./review.ts ");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn enter_chooses_the_current_agent_while_file_matches_refresh() {
    let mut rt = runtime();
    rt.paste("@r");
    rt.frame(0.0);
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.backend = Some(Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
        picker.mentions.directory = Some("/project".into());
        picker.mentions.catalog.push(Item::Agent(named("reviewer")));
        for path in ["readme.md", "reviewer.md"] {
            picker.mentions.files.push(Item::File(ProjectMatch {
                path: path.into(),
                kind: EntryKind::File,
            }));
        }
        picker.refresh_entries();
        assert_eq!(picker.entries[picker.selected].label(), "readme.md");
    });
    rt.poll = None; // Hold the next file reply until after Enter.
    rt.paste("eviewer");
    rt.frame(0.0);
    assert!(rt.state.composer.picker.loading());
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "@reviewer ");
    assert!(matches!(&rt.state.composer.draft.attachments[..],
        [Attachment::Agent(name)] if name == "reviewer"));
}

#[test]
fn deleting_a_selected_mention_does_not_leave_a_sendable_attachment() {
    let mut rt = runtime();
    rt.paste("@review");
    rt.frame(0.0);
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.mentions.directory = Some("/project".into());
        picker.mentions.files.push(Item::File(ProjectMatch {
            path: "review.ts".into(),
            kind: EntryKind::File,
        }));
        picker.refresh_entries();
    });
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.draft.attachments.len(), 1);
    rt.update(|s, _| s.draft.set_selection(0, s.draft.text.len()));
    press(&mut rt, Key::Delete, Mods::default());
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.state.composer.draft.attachments.is_empty());
}

#[test]
fn tab_navigates_a_directory_with_spaces_without_sending() {
    let mut rt = runtime();
    rt.paste("@rel");
    rt.frame(0.0);
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.mentions.files.push(Item::File(ProjectMatch {
            path: "release notes".into(),
            kind: EntryKind::Directory,
        }));
        picker.refresh_entries();
    });
    press(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.draft.text, "@release notes/");
    assert!(rt.state.composer.picker.open());
    assert!(!crate::composer::can_send(&rt.state));
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.mentions.files.push(Item::File(ProjectMatch {
            path: "release notes/today.md".into(),
            kind: EntryKind::File,
        }));
        picker.refresh_entries();
    });
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(rt.state.draft.text, "@./release notes/today.md ");
}

#[test]
fn real_field_consumes_picker_keys_and_commits_the_selected_skill() {
    let mut rt = runtime();
    rt.paste("🦀 @review");
    rt.frame(0.0);
    assert!(rt.state.composer.picker.open());
    rt.update(|s, _| {
        let picker = &mut s.composer.picker;
        picker.mentions.directory = Some("D:/test".into());
        picker.mentions.files.push(Item::File(ProjectMatch {
            path: "review.md".into(),
            kind: EntryKind::File,
        }));
        picker
            .mentions
            .catalog
            .push(Item::Agent(named("review-agent")));
        picker
            .mentions
            .catalog
            .push(Item::Skill(named("review-skill")));
        picker.refresh_entries();
    });
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    let tree = rt.accessibility_json().to_string();
    for label in ["review.md", "review-agent", "review-skill"] {
        assert!(tree.contains(label), "missing {label}: {tree}");
    }
    press(&mut rt, Key::Down, Mods::default());
    press(&mut rt, Key::Down, Mods::default());
    press(&mut rt, Key::Down, Mods::default());
    assert_eq!(rt.state.composer.picker.selected, 2);
    press(
        &mut rt,
        Key::Enter,
        Mods {
            ctrl: true,
            cmd: true,
            ..Mods::default()
        },
    );
    assert_eq!(rt.state.draft.text, "🦀 @review");
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "🦀 ");
    assert!(matches!(&rt.state.composer.draft.attachments[..],
        [Attachment::Skill{id, ..}] if id == "review-skill"));
    assert!(!rt.state.composer.picker.open());
    assert!(rt.state.draft.focused);
    assert!(rt.state.messages.is_empty());
    let (out, submitted) = bounded(1);
    rt.state.commands = Some(out);
    press(&mut rt, Key::Enter, Mods::default());
    let crate::transport::Command::Prompt(prompt) = submitted.try_recv().unwrap() else {
        panic!("expected native prompt")
    };
    assert_eq!(prompt.text, "🦀");
    assert_eq!(prompt.skills[0].id, "review-skill");
}

#[test]
fn tab_only_completes_and_shift_enter_records_a_path_without_a_file() {
    let mut rt = runtime();
    rt.paste("@a");
    rt.frame(0.0);
    let seed = |s: &mut State, _: &mut Tx| {
        let p = &mut s.composer.picker;
        p.mentions.directory = Some("D:/test".into());
        p.mentions.files.push(Item::File(ProjectMatch {
            path: "a #%.txt".into(),
            kind: EntryKind::File,
        }));
        p.refresh_entries();
    };
    rt.update(seed);
    press(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.draft.text, "@a #%.txt");
    assert!(rt.state.composer.draft.attachments.is_empty());

    let mut rt = runtime();
    rt.paste("@a");
    rt.frame(0.0);
    rt.update(seed);
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(rt.state.draft.text, "@./a #%.txt ");
    let (prompt, _) = rt
        .state
        .composer
        .draft
        .prepare(
            &rt.state.draft,
            "msg_x",
            codenomad_client::prompt::Delivery::Steer,
        )
        .unwrap();
    assert_eq!(prompt.text, "./a #%.txt");
    assert!(prompt.files.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn mentions_preserve_files_during_debounce_and_cache_catalogue_within_checkout() {
    let mut rt = runtime();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws-mentions".into();
    backend.session = "ses-1".into();
    backend.session_directory = Some("/repo".into());

    rt.update(|s, tx| {
        let picker = &mut s.composer.picker;
        picker.bind(backend.clone());

        // 1. Open `@f` -> initial file + catalogue reads start.
        s.draft.replace_text("@f");
        picker.changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(picker.open());
        assert!(picker.mentions.catalog_read.is_some());
        assert!(picker.mentions.file_read.is_some());

        // Deliver both replies.
        let (cat_cancel, _) = bounded(1);
        let (cat_tx, cat_rx) = bounded(1);
        picker.mentions.catalog_read = Some(Read {
            _cancel: cat_cancel,
            replies: cat_rx,
        });
        cat_tx
            .try_send(Reply {
                directory: "/repo".into(),
                items: vec![Item::Agent(named("reviewer"))],
                error: false,
            })
            .ok()
            .unwrap();

        let (file_cancel, _) = bounded(1);
        let (file_tx, file_rx) = bounded(1);
        picker.mentions.file_read = Some(Read {
            _cancel: file_cancel,
            replies: file_rx,
        });
        file_tx
            .try_send(Reply {
                directory: "/repo".into(),
                items: vec![Item::File(ProjectMatch {
                    path: "foo.rs".into(),
                    kind: EntryKind::File,
                })],
                error: false,
            })
            .ok()
            .unwrap();
        assert!(picker.poll(&s.reads, &s.wake, tx));
        assert_eq!(picker.mentions.files.len(), 1);
        assert_eq!(picker.entries[0].label(), "foo.rs");

        // 2. Typing `@fo` starts a new debounced file search WITHOUT clearing `mentions.files`.
        s.draft.replace_text("@fo");
        picker.changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(picker.mentions.file_read.is_some());
        assert_eq!(
            picker.mentions.files.len(),
            1,
            "previous file matches must stay visible while the next debounced search is pending"
        );
        assert_eq!(picker.entries[0].label(), "foo.rs");

        // 3. Closing and reopening `@` in the same checkout keeps the cached catalogue without
        //    re-fetching `Lookup::Mentions`.
        picker.close(&s.draft.text);
        assert!(picker.mentions.files.is_empty());
        assert_eq!(picker.mentions.catalog.len(), 1);
        s.draft.replace_text("hello @r");
        picker.changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(
            picker.mentions.catalog_read.is_none(),
            "reopening @ in the same checkout must reuse the cached mentions catalogue"
        );
        assert!(picker.entries.iter().any(|item| item.label() == "reviewer"));

        // 4. Invalidating mentions while open and closing before the refresh completes must
        //    keep the cache invalidated so reopening `@` starts a fresh catalogue read.
        picker.mentions_changed(&s.reads, &s.wake);
        assert!(
            picker.mentions.catalog_read.is_some(),
            "mentions_changed while open must start a catalogue refresh"
        );
        picker.close(&s.draft.text);
        assert!(picker.mentions.catalog_read.is_none());
        s.draft.replace_text("reopen @r");
        picker.changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(
            picker.mentions.catalog_read.is_some(),
            "reopening @ after closing an in-flight catalogue_changed refresh must reload the catalogue"
        );
        let (reopen_cancel, _) = bounded(1);
        let (reopen_tx, reopen_rx) = bounded(1);
        picker.mentions.catalog_read = Some(Read {
            _cancel: reopen_cancel,
            replies: reopen_rx,
        });
        reopen_tx
            .try_send(Reply {
                directory: "/repo".into(),
                items: vec![Item::Agent(named("reviewer"))],
                error: false,
            })
            .ok()
            .unwrap();
        assert!(picker.poll(&s.reads, &s.wake, tx));
        assert!(picker.mentions.catalog_read.is_none());

        // 5. Invalidating mentions while closed triggers a fresh catalogue read on next open.
        picker.close(&s.draft.text);
        picker.mentions_changed(&s.reads, &s.wake);
        s.draft.replace_text("again @r");
        picker.changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(
            picker.mentions.catalog_read.is_some(),
            "mentions_changed while closed must invalidate cached catalogue for the next open"
        );

        // 6. Binding a different worktree clears the cached mentions catalogue.
        let mut other_worktree = backend.clone();
        other_worktree.session_directory = Some("/repo-wt2".into());
        picker.bind(other_worktree);
        assert!(picker.mentions.catalog.is_empty());
        assert!(picker.mentions.directory.is_none());
    });
}
