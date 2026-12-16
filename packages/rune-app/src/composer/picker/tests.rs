use super::lookup::{Read, Reply};
use super::*;
use crate::{Phase, State, composer::draft::Attachment, init, platform, view};
use codenomad_client::{bounded, files::EntryKind, prompt_catalogue::ProjectMatch};
use rune::{Env, Mods, Runtime, WheelEvent};

fn runtime() -> Runtime<State> {
    let mut state = init();
    state.phase = Phase::Ready;
    state.composer.picker.set_attachments_supported(true);
    let (send, _receive) = bounded(1);
    state.commands = Some(send);
    let mut rt = Runtime::new(state, view, (680.0, 640.0), Env::new(false, 1.0));
    rt.poll = Some(|s, _, tx| s.composer.picker.poll(&s.reads, &s.wake, tx));
    rt.frame(0.0);
    let (x, y) = rt.find("composer").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    rt
}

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
fn press(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let event = KeyEvent { key, mods };
    rt.key(event.clone());
    rt.key_up(event);
    rt.frame(0.0);
    rt.frame(0.0);
}
fn named(name: &str) -> Named {
    Named {
        id: name.into(),
        name: name.into(),
        description: String::new(),
        primary: false,
        model: None,
    }
}

fn row_is_visible(rt: &Runtime<State>, index: usize) -> bool {
    let key = item_key(index);
    rt.elements()
        .iter()
        .any(|el| el.key.as_deref() == Some(&key) && el.visible[3] >= el.rect[3] - 0.01)
}

#[test]
fn keyboard_reveals_compact_mentions_and_described_commands() {
    for (query, row_height, visible_count) in [("@", 30.0, 7), ("/choice", 52.5, 4)] {
        let mut rt = runtime();
        rt.paste(query);
        rt.frame(0.0);
        rt.update(|s, _| {
            let picker = &mut s.composer.picker;
            if picker.slash() {
                picker.commands.items = (0..10)
                    .map(|index| {
                        Item::Command(Named {
                            description: "Run this command".into(),
                            ..named(&format!("choice-{index}"))
                        })
                    })
                    .collect();
            } else {
                picker.mentions.directory = Some("/project".into());
                picker.mentions.files = (0..10)
                    .map(|index| {
                        Item::File(ProjectMatch {
                            path: format!("choice-{index}.txt"),
                            kind: if index == 0 {
                                EntryKind::Directory
                            } else {
                                EntryKind::File
                            },
                        })
                    })
                    .collect();
            }
            picker.refresh_entries();
        });
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
        }

        let rows: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|el| {
                el.key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("prompt-picker-item-"))
            })
            .collect();
        assert_eq!(rows.len(), 10);
        for row in &rows {
            assert!(
                (row.rect[3] - row_height).abs() < 0.01,
                "{query}: {} has height {}, expected {row_height}",
                row.key.as_deref().unwrap(),
                row.rect[3]
            );
        }
        assert_eq!(
            rows.iter()
                .filter(|row| row.visible[3] >= row_height - 0.01)
                .count(),
            visible_count,
            "{query}: rows fully visible before scrolling"
        );

        assert!(!row_is_visible(&rt, 9));
        let (x, y) = rt.find(&item_key(0)).unwrap();
        rt.pointer_move(x, y);
        rt.frame(0.0);
        let down = KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        };
        for index in 1..10 {
            rt.key(down.clone());
            rt.key_up(down.clone());
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.composer.picker.selected, index, "{query}");
            assert!(row_is_visible(&rt, index), "{query}: each arrow reveals");
        }
        assert!(row_is_visible(&rt, 9), "{query}");

        let refresh = |s: &mut State, changed: bool| {
            let picker = &mut s.composer.picker;
            let (cancel, _) = bounded(1);
            let (out, replies) = bounded(1);
            let read = Some(Read {
                _cancel: cancel,
                replies,
            });
            let mut items = if picker.slash() {
                picker.commands.read = read;
                picker.commands.items.clone()
            } else {
                picker.mentions.file_read = read;
                picker.mentions.files.clone()
            };
            if changed {
                match &mut items[0] {
                    Item::File(file) => file.path = "nested/choice-0.txt".into(),
                    Item::Command(command) => command.description = command.description.repeat(20),
                    _ => panic!("expected a file or command"),
                }
            }
            out.try_send(Reply {
                directory: "/project".into(),
                items,
                error: false,
            })
            .ok()
            .unwrap();
        };
        rt.update(|s, _| refresh(s, false));
        let (x, y) = rt.find(&item_key(9)).unwrap();
        rt.wheel_event(WheelEvent::new(0.0, 700.0).at(x, y));
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
        }
        assert!(row_is_visible(&rt, 0), "{query}: wheel wins over refresh");
        assert!(!row_is_visible(&rt, 9), "{query}: wheel wins over refresh");
        assert_eq!(rt.state.composer.picker.selected, 9);

        for notched in [false, true] {
            press(&mut rt, Key::Down, Mods::default());
            let (x, y) = rt.find(&item_key(9)).unwrap();
            if notched {
                rt.set_wheel_glide(true);
            } else {
                rt.wheel_began();
            }
            for _ in 0..2 {
                rt.wheel_event(
                    WheelEvent::new(0.0, 90.0)
                        .at(x, y)
                        .precise(!notched)
                        .notch(notched),
                );
                rt.frame(0.016);
            }
            press(&mut rt, Key::Up, Mods::default());
            if !notched {
                rt.wheel_ended();
            }
            for _ in 0..12 {
                rt.frame(1.0 / 60.0);
            }
            assert!(row_is_visible(&rt, 8), "{query}: a new arrow wins");
        }

        press(&mut rt, Key::Down, Mods::default());
        let (x, y) = rt.find(&item_key(9)).unwrap();
        rt.wheel_began();
        rt.wheel_event(WheelEvent::new(0.0, 20.0).at(x, y).precise(true));
        rt.frame(0.016);
        press(&mut rt, Key::Down, Mods::default());
        rt.update(|s, _| refresh(s, true));
        rt.frame(0.016);
        rt.wheel_event(WheelEvent::new(0.0, 700.0).at(x, y).precise(true));
        rt.frame(0.016);
        rt.wheel_ended();
        rt.frame(0.016);
        assert!(row_is_visible(&rt, 0), "{query}: continuing wheel scrolls");

        press(&mut rt, Key::Up, Mods::default());
        for index in (0..8).rev() {
            press(&mut rt, Key::Up, Mods::default());
            assert_eq!(rt.state.composer.picker.selected, index, "{query}");
        }
        assert!(row_is_visible(&rt, 0), "{query}");
        if query == "/choice" {
            let (x, y) = rt.find(&item_key(0)).unwrap();
            rt.wheel_event(WheelEvent::new(0.0, -700.0).at(x, y));
            rt.paste("-");
            rt.frame(0.0);
            rt.frame(0.0);
            assert_eq!(rt.state.composer.picker.selected, 0);
            assert!(row_is_visible(&rt, 0));
            assert!(!row_is_visible(&rt, 9));
            for key in std::iter::once(Key::Backspace).chain(std::iter::repeat_n(Key::Down, 9)) {
                let event = KeyEvent {
                    key,
                    mods: Mods::default(),
                };
                rt.key(event.clone());
                rt.key_up(event);
            }
            rt.frame(0.0);
            rt.frame(0.0);
            assert!(row_is_visible(&rt, 9), "{query}: latest arrow wins");
        } else {
            for _ in 0..9 {
                press(&mut rt, Key::Down, Mods::default());
            }
        }
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(
            rt.state.draft.text,
            if query == "@" {
                "@./choice-9.txt "
            } else {
                "/choice-9 "
            }
        );
    }
}

#[test]
fn keyboard_reveals_the_name_above_an_oversized_description() {
    let mut rt = runtime();
    rt.state.composer.picker.commands.items = vec![
        Item::Command(named("choice-short")),
        Item::Command(Named {
            description: "The long description of this command wraps over many lines. ".repeat(120),
            ..named("choice-long")
        }),
    ];
    rt.paste("/choice");
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    press(&mut rt, Key::Down, Mods::default());
    let path = format!("/{}/", item_key(1));
    assert!(rt.elements().iter().any(|el| {
        el.key.as_deref() == Some(ROW_HEADING_KEY)
            && el.path.contains(&path)
            && el.rect[3] > 0.0
            && el.visible[3] >= el.rect[3] - 0.01
    }));
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "/choice-long ");
}

#[test]
fn refreshing_the_catalogue_keeps_the_active_command_by_identity() {
    let mut rt = runtime();
    rt.state.composer.picker.commands.items = ["zreview", "zrelease"]
        .into_iter()
        .map(|name| Item::Command(named(name)))
        .collect();
    rt.paste("/zre");
    rt.frame(0.0);
    press(&mut rt, Key::Down, Mods::default());
    let (cancel, _cancelled) = bounded(1);
    let (out, replies) = bounded(1);
    rt.update(|s, tx| {
        let picker = &mut s.composer.picker;
        assert_eq!(picker.entries[picker.selected].label(), "zrelease");
        picker.commands.read = Some(Read {
            _cancel: cancel,
            replies,
        });
        out.try_send(Reply {
            directory: "/project".into(),
            items: ["zrelease", "zreview"]
                .into_iter()
                .map(|name| Item::Command(named(name)))
                .collect(),
            error: false,
        })
        .ok()
        .unwrap();
        assert!(picker.poll(&s.reads, &s.wake, tx));
        assert_eq!(picker.selected, 0);
        assert_eq!(picker.entries[picker.selected].label(), "zrelease");
    });
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "/zrelease ");
}

#[test]
fn descriptions_added_above_a_command_keep_it_visible_at_the_same_index() {
    let mut rt = runtime();
    rt.state.composer.picker.commands.items = (0..10)
        .map(|index| Item::Command(named(&format!("choice-{index}"))))
        .collect();
    rt.paste("/choice");
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    for _ in 0..5 {
        press(&mut rt, Key::Down, Mods::default());
    }
    assert!(row_is_visible(&rt, 5));

    rt.update(|s, tx| {
        let picker = &mut s.composer.picker;
        let (cancel, _) = bounded(1);
        let (out, replies) = bounded(1);
        picker.commands.read = Some(Read {
            _cancel: cancel,
            replies,
        });
        let mut items = picker.commands.items.clone();
        for item in &mut items[..5] {
            if let Item::Command(command) = item {
                command.description = "Run this command".into();
            }
        }
        out.try_send(Reply {
            directory: "/project".into(),
            items,
            error: false,
        })
        .ok()
        .unwrap();
        assert!(picker.poll(&s.reads, &s.wake, tx));
    });
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(row_is_visible(&rt, 5));
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "/choice-5 ");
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
fn late_files_reveal_the_keyboard_selection_without_scrolling_for_pointer_selection() {
    for keyboard in [true, false] {
        let mut rt = runtime();
        rt.paste("@doc");
        rt.frame(0.0);
        rt.update(|s, _| {
            let picker = &mut s.composer.picker;
            picker.mentions.catalog = ["docs", "docs-review"]
                .into_iter()
                .map(|name| {
                    Item::Agent(Named {
                        description: "Work on documentation".into(),
                        ..named(name)
                    })
                })
                .collect();
            picker
                .mentions
                .catalog
                .push(Item::Skill(named("docs-skill")));
            picker.refresh_entries();
        });
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
        }
        if keyboard {
            press(&mut rt, Key::Down, Mods::default());
        } else {
            let (x, y) = rt.find(&item_key(1)).unwrap();
            rt.pointer_move(x, y);
            rt.frame(0.0);
        }
        assert_eq!(rt.state.composer.picker.selected, 1);

        rt.update(|s, tx| {
            let picker = &mut s.composer.picker;
            let (cancel, _) = bounded(1);
            let (out, replies) = bounded(1);
            picker.mentions.file_read = Some(Read {
                _cancel: cancel,
                replies,
            });
            out.try_send(Reply {
                directory: "/project".into(),
                items: (0..10)
                    .map(|index| {
                        Item::File(ProjectMatch {
                            path: format!("docs-{index}.txt"),
                            kind: EntryKind::File,
                        })
                    })
                    .collect(),
                error: false,
            })
            .ok()
            .unwrap();
            assert!(picker.poll(&s.reads, &s.wake, tx));
        });
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(row_is_visible(&rt, 11), keyboard);
        if keyboard {
            press(&mut rt, Key::Down, Mods::default());
            assert!(row_is_visible(&rt, 12));
            rt.update(|s, tx| {
                let picker = &mut s.composer.picker;
                picker.set_attachments_supported(false);
                picker.poll(&s.reads, &s.wake, tx);
            });
            for _ in 0..12 {
                rt.frame(1.0 / 60.0);
            }
            assert!(row_is_visible(&rt, 0));
            press(&mut rt, Key::Enter, Mods::default());
            assert_eq!(rt.state.draft.text, "./docs-0.txt ");
        } else {
            assert!(row_is_visible(&rt, 0));
        }
    }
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
fn selected_builtin_does_not_dispatch_an_identically_named_custom_command() {
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state.phase = Phase::Streaming;
    rt.state.composer.picker.add_test_command("compact");
    rt.paste("/compact");
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "/compact ");
    press(&mut rt, Key::Enter, Mods::default());
    assert!(receiver.try_recv().is_err());
    assert_eq!(rt.state.draft.text, "/compact ");
}

#[test]
fn rejected_typed_command_waits_for_its_custom_homonym_before_retry() {
    use crate::transport::{Command, PromptOutcome};

    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state.composer.picker.add_test_command("compact");
    rt.state.draft = TextEdit::new("/compact ");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Slash { attempt, name, .. } = receiver.try_recv().unwrap() else {
        panic!("expected custom command");
    };
    assert_eq!(name, "compact");
    crate::composer::acknowledge(&mut rt.state, &attempt, PromptOutcome::Rejected);
    assert_eq!(rt.state.draft.text, "/compact ");

    rt.state.composer.picker.commands.items.clear();
    assert!(rt.state.composer.picker.command_unavailable("/compact "));
    assert_eq!(
        rt.state.composer.picker.selected_command("/compact "),
        Some(("compact", ""))
    );
    assert!(!crate::composer::can_send(&rt.state));
    rt.state.composer.picker.add_test_command("compact");
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    assert!(matches!(
        receiver.try_recv(),
        Ok(Command::Slash { name, text, .. }) if name == "compact" && text.is_empty()
    ));
}

#[test]
fn held_enter_completes_a_command_without_executing_it() {
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state
        .composer
        .picker
        .commands
        .items
        .push(Item::Command(named("review")));
    rt.paste("/rev");
    rt.frame(0.0);
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt.key(enter.clone());
    rt.frame(0.0);
    assert_eq!(rt.state.draft.text, "/review ");
    rt.repeat_key(enter.clone());
    rt.key_up(enter);
    rt.frame(0.0);
    assert!(receiver.try_recv().is_err());
    press(&mut rt, Key::Enter, Mods::default());
    assert!(matches!(
        receiver.try_recv(),
        Ok(crate::transport::Command::Slash { .. })
    ));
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

#[test]
fn selected_slash_uses_command_lane_without_draining_attachments() {
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.paste("/rev");
    rt.frame(0.0);
    rt.update(|s, _| {
        s.composer.draft.attach(Attachment::Skill {
            id: "review".into(),
            name: "Review".into(),
        });
        s.composer
            .picker
            .commands
            .items
            .push(Item::Command(named("review")));
        s.composer.picker.refresh_entries();
    });
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "/review ");
    rt.paste("🦀 @./notes.txt @docs2 ensuite");
    rt.frame(0.0);
    rt.state
        .composer
        .draft
        .attach(Attachment::Path("./docs".into()));
    press(&mut rt, Key::Enter, Mods::default());
    let crate::transport::Command::Slash {
        attempt,
        name,
        text,
        ..
    } = receiver.try_recv().unwrap()
    else {
        panic!("expected native command")
    };
    assert_eq!(
        (name.as_str(), text.as_str()),
        ("review", "🦀 ./notes.txt @docs2 ensuite")
    );
    assert!(rt.state.messages.is_empty());
    assert_eq!(rt.state.composer.draft.attachments.len(), 2);
    crate::composer::acknowledge(
        &mut rt.state,
        &attempt,
        crate::transport::PromptOutcome::Rejected,
    );
    assert_eq!(
        rt.state.draft.text,
        "/review 🦀 @./notes.txt @docs2 ensuite"
    );
    assert_eq!(rt.state.composer.draft.attachments.len(), 2);
}

#[test]
fn pasted_known_command_uses_current_catalogue_without_requiring_picker_selection() {
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state
        .composer
        .picker
        .commands
        .items
        .push(Item::Command(named("review")));
    rt.paste("/review @docs 🦀");
    rt.frame(0.0);
    assert!(!rt.state.composer.picker.open());
    assert!(
        rt.state
            .composer
            .draft
            .attach(Attachment::Path("./docs".into()))
    );
    press(&mut rt, Key::Enter, Mods::default());
    let crate::transport::Command::Slash {
        attempt,
        name,
        text,
        ..
    } = receiver.try_recv().unwrap()
    else {
        panic!("expected native command")
    };
    assert_eq!((name.as_str(), text.as_str()), ("review", "./docs 🦀"));
    crate::composer::acknowledge(
        &mut rt.state,
        &attempt,
        crate::transport::PromptOutcome::Unconfirmed,
    );
    assert_eq!(rt.state.draft.text, "/review @docs 🦀");
    press(&mut rt, Key::Enter, Mods::default());
    assert!(receiver.try_recv().is_err());
    rt.state.draft = TextEdit::new("/review  ./docs 🦀");
    assert!(!crate::composer::can_send(&rt.state));
    rt.state.draft = TextEdit::new("a different prompt");
    assert!(crate::composer::can_send(&rt.state));
    rt.update(|s, tx| assert!(crate::composer::recall::step(s, true, true, tx)));
    assert_eq!(rt.state.draft.text, "/review ./docs 🦀");
    assert!(!crate::composer::can_send(&rt.state));
}

#[test]
fn rejected_b_does_not_release_recalled_a_with_a_lost_receipt() {
    use crate::transport::{Command, PromptOutcome};
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    for name in ["a", "b"] {
        rt.state
            .composer
            .picker
            .commands
            .items
            .push(Item::Command(named(name)));
    }
    let submit = |rt: &mut Runtime<State>, text: &str| {
        rt.update(|s, tx| {
            s.draft.replace_text(text);
            tx.focus("composer", false);
        });
        rt.frame(0.0);
        press(rt, Key::Enter, Mods::default());
        let Command::Slash { attempt, .. } = receiver.try_recv().unwrap() else {
            panic!("expected slash")
        };
        attempt
    };
    let a = submit(&mut rt, "/a one");
    crate::composer::acknowledge(&mut rt.state, &a, PromptOutcome::Unconfirmed);
    let b = submit(&mut rt, "/b two");
    crate::composer::acknowledge(&mut rt.state, &b, PromptOutcome::Rejected);
    rt.update(|s, tx| {
        assert!(crate::composer::recall::step(s, true, true, tx));
        assert_eq!(s.draft.text.trim(), "/b two");
        assert!(crate::composer::recall::step(s, true, true, tx));
    });
    assert_eq!(rt.state.draft.text.trim(), "/a one");
    assert!(crate::composer::actions::command_held(&rt.state));
    press(&mut rt, Key::Enter, Mods::default());
    assert!(receiver.try_recv().is_err());
    crate::composer::acknowledge(&mut rt.state, &b, PromptOutcome::Confirmed(b.clone()));
    assert!(crate::composer::actions::command_held(&rt.state));
    crate::composer::acknowledge(&mut rt.state, &a, PromptOutcome::Confirmed(a.clone()));
    assert!(!crate::composer::actions::command_held(&rt.state));
}

#[test]
fn editing_or_sending_a_dismissed_command_releases_its_picker_marker() {
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state
        .composer
        .picker
        .commands
        .items
        .push(Item::Command(named("review")));
    rt.paste("/rev");
    rt.frame(0.0);
    press(&mut rt, Key::Escape, Mods::default());
    assert!(!rt.state.composer.picker.open());
    rt.paste("iew");
    rt.frame(0.0);
    assert!(rt.state.composer.picker.open());
    press(&mut rt, Key::Enter, Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    let crate::transport::Command::Slash { attempt, .. } = receiver.try_recv().unwrap() else {
        panic!("expected command")
    };
    crate::composer::acknowledge(
        &mut rt.state,
        &attempt,
        crate::transport::PromptOutcome::Confirmed(attempt.clone()),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("composer").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    rt.paste("/");
    rt.frame(0.0);
    assert!(rt.state.composer.picker.open());
}

#[test]
fn catalogue_failure_cannot_fall_through_to_prompt() {
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    let (cancel, _cancelled) = bounded(1);
    let (out, replies) = bounded(1);
    rt.state.composer.picker.commands.read = Some(Read {
        _cancel: cancel,
        replies,
    });
    out.try_send(Reply {
        directory: String::new(),
        items: vec![],
        error: true,
    })
    .ok()
    .unwrap();
    rt.update(|s, tx| assert!(s.composer.picker.poll(&s.reads, &s.wake, tx)));
    rt.paste("/review 🦀");
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(receiver.try_recv().is_err());
    assert_eq!(rt.state.draft.text, "/review 🦀");
    assert!(rt.find("refresh-command-catalogue").is_some());
}

#[test]
fn removed_selected_command_never_degrades_to_a_prompt() {
    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state
        .composer
        .picker
        .commands
        .items
        .push(Item::Command(named("review")));
    rt.state
        .composer
        .draft
        .attach(Attachment::Path("./docs".into()));
    rt.paste("/rev");
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    rt.paste("résumé");
    rt.frame(0.0);
    rt.update(|s, _| s.composer.picker.commands.items.clear());
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "/review résumé");
    assert_eq!(rt.state.composer.draft.attachments.len(), 1);
    assert!(receiver.try_recv().is_err());
    assert!(rt.find("refresh-command-catalogue").is_some());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn reconnection_replaces_a_stale_catalogue_read_before_dispatch() {
    let mut rt = runtime();
    let backend = platform::block_on(Backend::connect("http://127.0.0.1:1/", "")).unwrap();
    let picker = &mut rt.state.composer.picker;
    picker.bind(backend);
    let (cancel, cancelled) = bounded(1);
    let (_out, replies) = bounded(1);
    picker.commands.read = Some(Read {
        _cancel: cancel,
        replies,
    });
    let (events, incoming) = bounded(1);
    rt.state.incoming = Some(incoming);
    events
        .try_send(crate::transport::Event::AgentHint(true))
        .unwrap();
    crate::poll_chat(&mut rt.state, 1);
    assert!(cancelled.is_closed());
    assert!(rt.state.composer.picker.command_pending("/new argument"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn live_command_updates_coalesce_and_fence_a_stale_catalogue() {
    use codenomad_client::transport::{Event, WorkspaceEvent};
    let mut rt = runtime();
    let backend = platform::block_on(Backend::connect("http://127.0.0.1:1/", "")).unwrap();
    let picker = &mut rt.state.composer.picker;
    picker.bind(backend);
    let (cancel, cancelled) = bounded(1);
    let (results, replies) = bounded(1);
    picker.commands.read = Some(Read {
        _cancel: cancel,
        replies,
    });
    let (events, incoming) = bounded(2);
    rt.state.incoming = Some(incoming);
    for _ in 0..2 {
        events
            .try_send(Event::Workspace(WorkspaceEvent::CommandsChanged))
            .unwrap();
    }
    crate::poll_chat(&mut rt.state, 2);
    assert!(!cancelled.is_closed());
    results
        .try_send(Reply {
            directory: "/stale".into(),
            items: vec![Item::Command(named("obsolete"))],
            error: false,
        })
        .ok()
        .unwrap();
    rt.update(|s, tx| {
        let picker = &mut s.composer.picker;
        assert!(picker.poll(&s.reads, &s.wake, tx));
        assert!(!picker.commands.dirty);
        assert!(picker.command_pending("/new argument"));
        assert!(picker.selected_command("/obsolete").is_none());
    });
}

#[test]
fn literal_space_is_the_only_command_argument_separator() {
    let mut p = Picker::default();
    p.commands.items.push(Item::Command(named("review")));
    assert_eq!(p.selected_command("/review @./a"), Some(("review", "@./a")));
    assert!(p.selected_command("/review\targument").is_none());
    assert!(p.selected_command("/review\nargument").is_none());
}

#[test]
fn caret_motion_does_not_disable_the_visible_command() {
    let mut rt = runtime();
    rt.state
        .composer
        .picker
        .commands
        .items
        .push(Item::Command(named("review")));
    rt.paste("/review");
    rt.frame(0.0);
    press(&mut rt, Key::Left, Mods::default());
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "/review ");
    assert!(!rt.state.composer.picker.open());
}

#[test]
fn changing_text_after_the_caret_reopens_a_dismissed_command() {
    let mut rt = runtime();
    rt.state
        .composer
        .picker
        .commands
        .items
        .push(Item::Command(named("review")));
    rt.paste("/reiew argument");
    rt.frame(0.0);
    press(&mut rt, Key::Home, Mods::default());
    for _ in 0..3 {
        press(&mut rt, Key::Right, Mods::default());
    }
    rt.paste("v");
    rt.frame(0.0);
    assert_eq!(rt.state.draft.text, "/review argument");
    assert!(rt.state.composer.picker.open());
    press(&mut rt, Key::Escape, Mods::default());
    press(&mut rt, Key::Delete, Mods::default());
    assert_eq!(rt.state.draft.text, "/revew argument");
    assert!(rt.state.composer.picker.open());
}

#[test]
fn empty_picker_does_not_block_send_newline_or_tab_and_click_restores_focus() {
    let mut rt = runtime();
    let (out, submitted) = bounded(2);
    rt.state.commands = Some(out);

    // 1. Empty @ mention ("No matches"): Shift+Enter closes picker and inserts newline.
    rt.paste("contact @nobody");
    rt.frame(0.0);
    assert!(rt.state.composer.picker.open());
    assert!(rt.state.composer.picker.entries.is_empty());
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert!(!rt.state.composer.picker.open());
    assert_eq!(rt.state.draft.text, "contact @nobody\n");

    // 2. Empty @ mention: Enter closes picker and sends the prompt instead of stalling.
    rt.update(|s, tx| {
        s.draft.replace_text("email @nomatch");
        s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
        tx.focus("composer", false);
    });
    rt.frame(0.0);
    assert!(rt.state.composer.picker.open());
    assert!(rt.state.composer.picker.entries.is_empty());
    press(&mut rt, Key::Enter, Mods::default());
    assert!(!rt.state.composer.picker.open());
    let crate::transport::Command::Prompt(prompt) = submitted.try_recv().unwrap() else {
        panic!("expected empty-picker Enter to submit prompt")
    };
    assert_eq!(prompt.text, "email @nomatch");

    // 3. Empty @ mention: Tab closes picker without trapping keyboard focus.
    rt.update(|s, tx| {
        s.draft.replace_text("@stillnone");
        s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
        tx.focus("composer", false);
    });
    rt.frame(0.0);
    assert!(rt.state.composer.picker.open());
    press(&mut rt, Key::Tab, Mods::default());
    assert!(!rt.state.composer.picker.open());

    // 4. Clicking an entry in a populated prompt picker restores focus to the composer.
    rt.update(|s, tx| {
        s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
        assert!(!s.composer.picker.open());
        s.draft.replace_text("@rev");
        s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
        assert!(s.composer.picker.open());
        s.composer.picker.mentions.directory = Some("D:/test".into());
        s.composer
            .picker
            .mentions
            .files
            .push(Item::File(ProjectMatch {
                path: "review.md".into(),
                kind: EntryKind::File,
            }));
        s.composer.picker.refresh_entries();
        tx.focus("composer", false);
    });
    for _ in 0..4 {
        rt.frame(0.02);
    }
    let (rx, ry) = rt.find(&item_key(0)).expect("prompt picker row");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    for _ in 0..4 {
        rt.frame(0.02);
    }
    assert!(
        rt.state.draft.focused,
        "clicking a prompt picker entry must restore focus to the composer editor"
    );
}

#[test]
fn final_input_recalling_custom_compact_preserves_the_selected_builtin_draft() {
    recall_custom_over_builtin("compact");
}

#[test]
fn final_input_recalling_custom_undo_preserves_the_selected_builtin_draft() {
    recall_custom_over_builtin("undo");
}

fn recall_custom_over_builtin(command: &str) {
    use crate::composer::{acknowledge, can_send, recall};
    use crate::transport::{Command, PromptOutcome};

    let mut rt = runtime();
    let (sender, receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state.phase = Phase::Streaming;
    rt.state.composer.picker.add_test_command(command);
    let send_custom = |rt: &mut Runtime<State>, stage: &str| {
        press(rt, Key::Enter, Mods::default());
        let Ok(Command::Slash {
            attempt,
            name,
            text,
            ..
        }) = receiver.try_recv()
        else {
            panic!("{stage}: expected custom /{command}");
        };
        assert_eq!((name.as_str(), text.as_str()), (command, ""));
        acknowledge(
            &mut rt.state,
            &attempt,
            PromptOutcome::Confirmed(attempt.clone()),
        );
    };

    let draft = format!("/{command} ");
    rt.paste(&draft);
    rt.frame(0.0);
    send_custom(&mut rt, "initial send");
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.0);
    rt.paste(draft.trim_end());
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, draft);
    assert!(!can_send(&rt.state), "built-in /{command} waits for idle");

    let skill = Attachment::Skill {
        id: "review".into(),
        name: "Review".into(),
    };
    rt.update(|s, tx| {
        assert!(s.composer.draft.attach(skill.clone()));
        assert!(recall::step(s, true, true, tx));
    });
    rt.frame(0.0);
    assert_eq!(rt.state.draft.text, draft);
    assert!(rt.state.composer.draft.attachments.is_empty());
    send_custom(&mut rt, "recall");

    assert!(rt.state.composer.recall.is_none());
    assert_eq!(rt.state.draft.text, draft);
    assert_eq!(rt.state.composer.draft.attachments, [skill]);
    assert!(
        !can_send(&rt.state),
        "restored /{command} must remain built-in"
    );
}

#[test]
fn recalling_a_builtin_does_not_inherit_the_custom_draft_route() {
    use crate::composer::{can_send, recall};

    let mut rt = runtime();
    let (sender, _receiver) = bounded(1);
    rt.state.commands = Some(sender);
    rt.state.phase = Phase::Streaming;
    assert!(recall::record(&mut rt.state, "/redo".into(), true));
    rt.state.composer.picker.add_test_command("redo");
    rt.paste("/redo ");
    rt.frame(0.0);
    assert!(can_send(&rt.state));
    rt.update(|s, tx| {
        assert!(recall::step(s, true, true, tx));
        assert_eq!(s.draft.text, "/redo");
        assert!(!can_send(s), "recalled built-in waits for idle");
        assert!(recall::step(s, false, true, tx));
        assert_eq!(s.draft.text, "/redo ");
        assert!(can_send(s), "restored custom command can run");
        s.composer.picker.commands.items.clear();
        assert!(s.composer.picker.command_unavailable(&s.draft.text));
    });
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
        picker.changed(&s.draft, &s.reads, &s.wake);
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
        picker.changed(&s.draft, &s.reads, &s.wake);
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
        picker.changed(&s.draft, &s.reads, &s.wake);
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
        picker.changed(&s.draft, &s.reads, &s.wake);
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
        picker.changed(&s.draft, &s.reads, &s.wake);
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
