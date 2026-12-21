use super::super::lookup::{Read, Reply};
use super::*;
use codenomad_client::files::EntryKind;
use rune::WheelEvent;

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
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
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
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        tx.focus("composer", false);
    });
    rt.frame(0.0);
    assert!(rt.state.composer.picker.open());
    press(&mut rt, Key::Tab, Mods::default());
    assert!(!rt.state.composer.picker.open());

    // 4. Clicking an entry in a populated prompt picker restores focus to the composer.
    rt.update(|s, tx| {
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(!s.composer.picker.open());
        s.draft.replace_text("@rev");
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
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
