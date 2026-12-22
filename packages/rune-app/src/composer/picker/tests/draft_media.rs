use super::*;
use crate::composer::draft::{Attachment, MAX_FILES, MAX_PARTS};
#[cfg(not(target_arch = "wasm32"))]
use crate::composer::draft_storage::SavedParts;
use crate::transport::{Command, PromptOutcome};
use codenomad_client::prompt::{Delivery, Mention};
#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;
use std::sync::Arc;

fn media_device(name: &str, mime: &str, bytes: &[u8], token: Option<&str>) -> Attachment {
    Attachment::Device {
        name: name.into(),
        mime: mime.into(),
        bytes: Arc::from(bytes),
        token: token.map(str::to_owned),
    }
}

#[test]
fn exposes_only_current_draft_media_and_preserves_other_mentions_and_slash_commands() {
    let mut rt = runtime();
    let img_bytes: Arc<[u8]> = Arc::from(&b"png-bytes"[..]);
    let audio_bytes: Arc<[u8]> = Arc::from(&b"mp3-bytes"[..]);
    let video_bytes: Arc<[u8]> = Arc::from(&b"mp4-bytes"[..]);
    rt.update(|s, _| {
        s.composer.draft.attachments = vec![
            Attachment::Device {
                name: "shot.png".into(),
                mime: "image/png".into(),
                bytes: Arc::clone(&img_bytes),
                token: None,
            },
            Attachment::Device {
                name: "voice.mp3".into(),
                mime: "audio/mpeg".into(),
                bytes: Arc::clone(&audio_bytes),
                token: None,
            },
            Attachment::Device {
                name: "clip.mp4".into(),
                mime: "video/mp4".into(),
                bytes: Arc::clone(&video_bytes),
                token: None,
            },
            // Excluded: text/plain line snapshot, PDF, empty device, project file, agent, skill, pasted.
            media_device(
                "src/main.rs#10-25",
                "text/plain",
                b"line 10",
                Some("[./src/main.rs#10-25]"),
            ),
            media_device("spec.pdf", "application/pdf", b"%PDF", None),
            media_device("empty.png", "image/png", b"", None),
            Attachment::Project {
                name: "readme.md".into(),
                path: "./readme.md".into(),
                uri: "file:///project/readme.md".into(),
                directory: false,
            },
            Attachment::Agent("reviewer".into()),
            Attachment::Skill {
                id: "sk_1".into(),
                name: "audit".into(),
            },
            Attachment::Pasted {
                id: 1,
                text: Arc::from("long pasted text"),
            },
        ];
    });

    // Render chips while the picker is closed, then open `@`: the picker holds only `Weak<[u8]>`
    // refs and must add no strong `Arc` owners.
    rt.frame(0.0);
    let strong_before = [
        Arc::strong_count(&img_bytes),
        Arc::strong_count(&audio_bytes),
        Arc::strong_count(&video_bytes),
    ];
    rt.paste("@");
    crate::strings::with_locale("en", || {
        rt.frame(0.0);
        assert_eq!(
            crate::strings::t("unifiedPicker.sections.attachments"),
            "ATTACHMENTS"
        );
        assert!(rt.find("prompt-picker-section-attachments").is_some());
    });
    crate::strings::with_locale("fr", || {
        rt.frame(0.0);
        assert_eq!(
            crate::strings::t("unifiedPicker.sections.attachments"),
            "PIÈCES JOINTES"
        );
        assert!(rt.find("prompt-picker-section-attachments").is_some());
    });
    let media_names: Vec<&str> = rt
        .state
        .composer
        .picker
        .entries
        .iter()
        .filter_map(|item| match item {
            Item::Media(media) => Some(media.name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(media_names, vec!["shot.png", "voice.mp3", "clip.mp4"]);
    if let Item::Media(shot) = &rt.state.composer.picker.entries[0] {
        let (primary, secondary, accessible) = shot.display_row();
        assert_eq!(primary, "shot.png");
        assert_eq!(secondary.as_deref(), Some("image/png"));
        assert!(!secondary.as_deref().unwrap_or("").contains("shot.png"));
        assert_eq!(accessible, "shot.png (image/png)");
    } else {
        panic!("expected media entry first");
    }
    assert_eq!(
        [
            Arc::strong_count(&img_bytes),
            Arc::strong_count(&audio_bytes),
            Arc::strong_count(&video_bytes),
        ],
        strong_before,
        "opening the @ picker must add no strong Arc owners"
    );

    // Querying `@.` shows workspace root, never draft media.
    rt.paste(".");
    rt.frame(0.0);
    assert!(
        rt.state
            .composer
            .picker
            .entries
            .iter()
            .all(|item| !matches!(item, Item::Media(_)))
    );

    // Capabilities off (`attachments_supported == false`) hides media entries.
    rt.update(|s, _| {
        s.draft.replace_text("@");
        s.composer.picker.set_attachments_supported(false);
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
    });
    assert!(
        rt.state
            .composer
            .picker
            .entries
            .iter()
            .all(|item| !matches!(item, Item::Media(_)))
    );

    // Slash commands remain unaffected even when media attachments exist.
    rt.update(|s, _| {
        s.composer.picker.set_attachments_supported(true);
        s.composer.picker.add_test_command("review");
        s.draft.replace_text("/rev");
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
    });
    assert!(
        rt.state
            .composer
            .picker
            .entries
            .iter()
            .all(|item| matches!(item, Item::Command(_)))
    );
}

#[test]
fn selects_reuses_markers_and_computes_utf16_file_mention_after_expansion_and_path_resolution() {
    let mut rt = runtime();
    rt.update(|s, _| {
        // Pre-attach clipboard image (`[Image #1]`), device audio/video (`token: None`),
        // a project file, and a long paste whose body contains a decoy `[Image #1]`.
        s.composer.draft.attachments = vec![
            media_device("pasted.png", "image/png", b"IMG1", Some("[Image #1]")),
            media_device("voice.mp3", "audio/mpeg", b"AUD1", None),
            media_device("clip.mp4", "video/mp4", b"VID1", None),
            Attachment::Project {
                name: "main.rs".into(),
                path: "./src/main.rs".into(),
                uri: "file:///project/src/main.rs".into(),
                directory: false,
            },
            Attachment::Pasted {
                id: 1,
                text: Arc::from("🦀 decoy [Image #1] expanded"),
            },
        ];
        // Build draft with literal decoy `[Image #1]` (bytes 4..14), long paste `[pasted #1]`,
        // and `@./src/main.rs`, keeping composer focus intact and leaving trailing text unmarked.
        s.draft
            .replace_text("See [Image #1] [pasted #1] @./src/main.rs ");
        crate::composer::literal::restore(&mut s.draft, std::slice::from_ref(&(4..14)));
    });

    // Mention the pasted image via `@pasted` -> reuses `[Image #1]` without duplicating attachment.
    rt.paste("@pasted");
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.draft.text.ends_with("[Image #1] "));
    // Add punctuation immediately after marker and mention audio via Shift+Enter + video via click.
    rt.update(|s, _| {
        s.draft
            .set_selection(s.draft.text.len() - 1, s.draft.text.len());
        s.draft.insert(", ");
    });
    rt.paste("@audio");
    rt.frame(0.0);
    press(
        &mut rt,
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert!(rt.state.draft.text.ends_with("[Audio #1] "));
    assert!(
        rt.state
            .composer
            .draft
            .attachments
            .iter()
            .all(|part| !matches!(part, Attachment::Path(_))),
        "Shift+Enter on draft media must never create Attachment::Path"
    );

    rt.paste("@video");
    rt.frame(0.0);
    let (x, y) = rt.find(&item_key(0)).expect("video picker row");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    assert!(rt.state.draft.text.ends_with("[Video #1] "));
    assert!(rt.state.draft.focused);

    // Selecting `pasted.png` a second time reuses `[Image #1]` and never duplicates the attachment.
    rt.paste("@pasted");
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.composer.draft.attachments.len(), 5);

    let (prompt, _) = rt
        .state
        .composer
        .draft
        .prepare(&rt.state.draft, "msg_media", Delivery::Steer)
        .unwrap();
    let expected_text = "See [Image #1] 🦀 decoy [Image #1] expanded ./src/main.rs [Image #1], [Audio #1] [Video #1] [Image #1]";
    assert_eq!(prompt.text, expected_text);
    // 3 media devices + 1 project file = 4 files (no duplicates).
    assert_eq!(prompt.files.len(), 4);

    let expected_mention = |needle: &str| {
        let pos = expected_text.find(needle).unwrap();
        let start = expected_text[..pos].encode_utf16().count();
        Some(Mention {
            start,
            end: start + needle.encode_utf16().count(),
            text: needle.into(),
        })
    };
    // First real `[Image #1]` is right after `./src/main.rs ` (skipping both literal and expanded decoys).
    let img_pos = expected_text.find("./src/main.rs [Image #1]").unwrap() + "./src/main.rs ".len();
    let img_start = expected_text[..img_pos].encode_utf16().count();
    assert_eq!(
        prompt.files[0].mention,
        Some(Mention {
            start: img_start,
            end: img_start + "[Image #1]".encode_utf16().count(),
            text: "[Image #1]".into(),
        })
    );
    assert_eq!(prompt.files[1].mention, expected_mention("[Audio #1]"));
    assert_eq!(prompt.files[2].mention, expected_mention("[Video #1]"));
    assert_eq!(prompt.files[3].mention, None);
}

#[test]
fn disambiguates_duplicate_names_tab_ime_reordering_removal_and_limits() {
    let mut rt = runtime();
    rt.update(|s, _| {
        s.composer.draft.attachments = vec![
            media_device("photo.png", "image/png", b"FIRST_PNG", None),
            media_device("photo.png", "image/png", b"SECOND_PNG", None),
        ];
    });
    rt.paste("@photo");
    rt.frame(0.0);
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
        vec!["photo.png (#1)".to_owned(), "photo.png (#2)".to_owned()]
    );

    // Tab completes without allocating a token or closing the picker.
    press(&mut rt, Key::Tab, Mods::default());
    assert_eq!(rt.state.draft.text, "@photo.png");
    assert!(rt.state.composer.picker.open());
    assert!(
        rt.state
            .composer
            .draft
            .attachments
            .iter()
            .all(|part| { matches!(part, Attachment::Device { token: None, .. }) })
    );

    // IME composition blocks Enter selection while composing.
    rt.ime(rune::edit::Ime::Preedit("に".into(), None, Vec::new()));
    press(&mut rt, Key::Enter, Mods::default());
    assert!(rt.state.composer.picker.open());
    rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
    rt.frame(0.0);

    // Move selection to `photo.png (#2)`, then reorder `draft.attachments` while picker is open.
    press(&mut rt, Key::Down, Mods::default());
    rt.update(|s, _| {
        s.composer.draft.attachments.swap(0, 1);
    });
    // Even before poll refreshes, selecting the cached entry resolves exact `SECOND_PNG` by Weak ptr!
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "[Image #1] ");
    assert!(matches!(
        &rt.state.composer.draft.attachments[0],
        Attachment::Device { bytes, token: Some(tok), .. } if bytes.as_ref() == b"SECOND_PNG" && tok == "[Image #1]"
    ));
    assert!(matches!(
        &rt.state.composer.draft.attachments[1],
        Attachment::Device { bytes, token: None, .. } if bytes.as_ref() == b"FIRST_PNG"
    ));

    // Removing the attachment while the picker is open refuses stale selection cleanly.
    rt.paste("@photo");
    rt.frame(0.0);
    rt.update(|s, _| {
        s.composer.draft.attachments.clear();
    });
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "[Image #1] @photo");
    assert!(rt.state.composer.draft.attachments.is_empty());

    // Mentioning an existing attachment still succeeds at MAX_FILES / MAX_PARTS because no new part is added.
    let mut rt = runtime();
    rt.update(|s, _| {
        for i in 0..MAX_FILES {
            s.composer.draft.attachments.push(media_device(
                &format!("img{i}.png"),
                "image/png",
                &[i as u8 + 1],
                None,
            ));
        }
        for i in 0..(MAX_PARTS - MAX_FILES) {
            s.composer
                .draft
                .attachments
                .push(Attachment::Agent(format!("agent-{i}")));
        }
    });
    rt.paste("@img0");
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "[Image #1] ");
    assert_eq!(rt.state.composer.draft.attachments.len(), MAX_PARTS);
}

#[test]
fn supports_native_restore_excludes_lost_parts_handles_removal_and_recall() {
    // 1. SavedParts native restore preserves intact media and excludes lost blobs.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut draft = Draft::default();
        assert!(draft.attach(media_device("kept.png", "image/png", b"KEPT", None)));
        assert!(draft.attach(media_device("lost.mp4", "video/mp4", b"LOST", None)));
        let saved = SavedParts::capture(&draft, false, &TextEdit::new("")).unwrap();
        let kept_blob = saved.blobs().next().unwrap();
        let mut blobs = HashMap::new();
        blobs.insert(kept_blob.digest.clone(), kept_blob.bytes.clone().unwrap());
        let mut decoded = SavedParts::decode(&saved.encode()).unwrap();
        decoded.set_blob_bytes(|digest| blobs.get(digest).cloned());
        let (restored, missing) = decoded.restore();
        assert!(missing);
        assert_eq!(restored.attachments.len(), 1);

        let mut rt = runtime();
        rt.update(|s, _| {
            s.composer.draft = restored;
            s.composer.attachments_missing = missing;
        });
        rt.paste("@");
        rt.frame(0.0);
        let names: Vec<&str> = rt
            .state
            .composer
            .picker
            .entries
            .iter()
            .filter_map(|item| match item {
                Item::Media(media) => Some(media.name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, vec!["kept.png"]);
    }

    // 2. Prompt recall brings back its draft media for `@` selection.
    let mut rt = runtime();
    let (cmd_tx, cmd_rx) = bounded(2);
    rt.state.commands = Some(cmd_tx);
    rt.update(|s, _| {
        s.draft.replace_text("inspect ");
        s.composer.draft.attachments.push(media_device(
            "recalled.png",
            "image/png",
            b"RECALLED",
            None,
        ));
    });
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(sent) = cmd_rx.try_recv().unwrap() else {
        panic!("expected sent prompt");
    };
    let id = sent.id.unwrap();
    rt.update(|s, _| crate::composer::acknowledge(s, &id, PromptOutcome::Confirmed(id.clone())));
    assert!(rt.state.composer.draft.attachments.is_empty());

    rt.update(|s, tx| assert!(crate::composer::recall::step(s, true, true, tx)));
    assert_eq!(rt.state.composer.draft.attachments.len(), 1);
    rt.paste("@recalled");
    rt.frame(0.0);
    let recalled_names: Vec<&str> = rt
        .state
        .composer
        .picker
        .entries
        .iter()
        .filter_map(|item| match item {
            Item::Media(media) => Some(media.name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(recalled_names, vec!["recalled.png"]);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(crate::composer::can_send(&rt.state));
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Prompt(resent) = cmd_rx.try_recv().unwrap() else {
        panic!("expected resent prompt with recalled media mention");
    };
    assert_eq!(resent.text, "inspect [Image #1]");
    assert_eq!(resent.files.len(), 1);
    assert_eq!(
        resent.files[0].mention,
        Some(Mention {
            start: "inspect ".encode_utf16().count(),
            end: "inspect [Image #1]".encode_utf16().count(),
            text: "[Image #1]".into(),
        })
    );
    drop(cmd_rx);

    // 3. Backspacing one of two markers keeps the attachment; chip remove clears non-literal only.
    let mut rt = runtime();
    rt.update(|s, _| {
        s.composer
            .draft
            .attachments
            .push(media_device("pic.png", "image/png", b"PIC", None));
        s.draft.replace_text("Keep [Image #1] and ");
        crate::composer::literal::restore(&mut s.draft, std::slice::from_ref(&(5..15)));
    });
    rt.paste("@pic");
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    // Literal `[Image #1]` already existed, so `pic.png` gets `[Image #2]`.
    assert_eq!(rt.state.draft.text, "Keep [Image #1] and [Image #2] ");
    rt.paste("@pic");
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(
        rt.state.draft.text,
        "Keep [Image #1] and [Image #2] [Image #2] "
    );
    // Backspacing the second `[Image #2]` keeps the attachment because the first remains.
    rt.update(|s, _| s.draft.set_caret(s.draft.text.len() - 1));
    press(&mut rt, Key::Backspace, Mods::default());
    assert_eq!(rt.state.composer.draft.attachments.len(), 1);
    assert_eq!(rt.state.draft.text, "Keep [Image #1] and [Image #2]  ");
    // Chip remove removes the remaining active `[Image #2]` and keeps literal `[Image #1]`.
    rt.update(|s, _| s.composer.draft.remove(&mut s.draft, 0));
    assert!(rt.state.composer.draft.attachments.is_empty());
    assert_eq!(rt.state.draft.text, "Keep [Image #1] and   ");

    // 4. Scope renewal clears picker media immediately.
    let mut rt = runtime();
    rt.update(|s, _| {
        s.composer
            .draft
            .attachments
            .push(media_device("clip.mp4", "video/mp4", b"VID", None));
    });
    rt.paste("@clip");
    rt.frame(0.0);
    assert_eq!(rt.state.composer.picker.entries.len(), 1);
    rt.update(|s, _| {
        s.renew_scope();
        s.composer.picker.reset();
    });
    assert!(!rt.state.composer.picker.open());
    assert!(rt.state.composer.picker.entries.is_empty());
}

#[test]
fn isolates_shared_blob_duplicates_hijacked_tokens_partial_selection_and_selection_identity() {
    // 1. Two restored parts sharing the exact same Arc<[u8]> blob and same name stay distinct.
    let mut rt = runtime();
    let shared: Arc<[u8]> = Arc::from(&b"SHARED_BLOB"[..]);
    rt.update(|s, _| {
        s.composer.draft.attachments = vec![
            Attachment::Device {
                name: "dup.png".into(),
                mime: "image/png".into(),
                bytes: Arc::clone(&shared),
                token: Some("[Image #1]".into()),
            },
            Attachment::Device {
                name: "dup.png".into(),
                mime: "image/png".into(),
                bytes: Arc::clone(&shared),
                token: None,
            },
        ];
    });
    rt.paste("@dup");
    rt.frame(0.0);
    assert_eq!(rt.state.composer.picker.entries.len(), 2);
    // Arrow down to the untokened second shared-Arc copy; replacing it must reset selection
    // rather than silently redirecting to another media item.
    press(&mut rt, Key::Down, Mods::default());
    assert_eq!(rt.state.composer.picker.selected, 1);
    rt.update(|s, _| {
        s.composer.draft.attachments[1] = media_device("dup.png", "image/png", b"OTHER", None);
        s.composer
            .picker
            .draft_updated(&s.draft, &s.composer.draft, &s.reads, &s.wake);
    });
    assert_eq!(
        rt.state.composer.picker.selected, 0,
        "replacing the selected media item must not silently redirect keyboard selection"
    );

    // 2. Two parts sharing the same restored token or a hijacked token never bind the same span
    // or reinterpret non-canonical tokens in `prepare` or `draft.remove`.
    let mut draft = Draft::default();
    draft.attachments = vec![
        Attachment::Device {
            name: "a.png".into(),
            mime: "image/png".into(),
            bytes: Arc::clone(&shared),
            token: Some("[Image #1]".into()),
        },
        Attachment::Device {
            name: "b.png".into(),
            mime: "image/png".into(),
            bytes: Arc::from(&b"B_BLOB"[..]),
            token: Some("[Image #1]".into()),
        },
        Attachment::Device {
            name: "hijack.png".into(),
            mime: "image/png".into(),
            bytes: Arc::from(&b"HIJACK"[..]),
            token: Some("hello".into()),
        },
        Attachment::Device {
            name: "wrong-kind.png".into(),
            mime: "image/png".into(),
            bytes: Arc::from(&b"WRONG"[..]),
            token: Some("[Audio #1]".into()),
        },
    ];
    let mut edit = TextEdit::new("hello [Image #1] [Audio #1]");
    let (prompt, _) = draft.prepare(&edit, "msg_safe", Delivery::Steer).unwrap();
    assert_eq!(prompt.files.len(), 4);
    for file in &prompt.files {
        assert_eq!(
            file.mention, None,
            "duplicate or hijacked tokens must never emit Prompt::File.mention"
        );
    }
    // Removing the hijacked attachment or a contested duplicate must not delete plain prose
    // or another part's contested marker.
    draft.remove(&mut edit, 2);
    assert_eq!(edit.text, "hello [Image #1] [Audio #1]");
    draft.remove(&mut edit, 0);
    assert_eq!(edit.text, "hello [Image #1] [Audio #1]");
    // Selecting a restored attachment whose token was hijacked allocates a fresh canonical marker
    // instead of reusing the hijacked text.
    let mut rt = runtime();
    rt.update(|s, _| {
        s.composer.draft.attachments = vec![media_device(
            "hijack.png",
            "image/png",
            b"HIJACK",
            Some("hello"),
        )];
    });
    rt.paste("hello @hijack");
    rt.frame(0.0);
    press(&mut rt, Key::Enter, Mods::default());
    assert_eq!(rt.state.draft.text, "hello [Image #1] ");
    assert!(matches!(
        &rt.state.composer.draft.attachments[0],
        Attachment::Device { token: Some(tok), .. } if tok == "[Image #1]"
    ));

    // 3. Partial-selection deletion that damages the only remaining occurrence detaches;
    // selecting only the first of two intact occurrences preserves the attachment.
    let mut draft = Draft::default();
    draft.attachments.push(media_device(
        "pic.png",
        "image/png",
        b"PIC",
        Some("[Image #1]"),
    ));
    let mut edit = TextEdit::new("[Image #1] [Image #1]");
    // Select `[Image #1] [Ima` (0..15): covers first and cuts second -> detaches.
    edit.set_selection(0, 15);
    assert!(draft.delete_mention(&mut edit, true));
    assert!(draft.attachments.is_empty());

    let mut draft = Draft::default();
    draft.attachments.push(media_device(
        "pic.png",
        "image/png",
        b"PIC",
        Some("[Image #1]"),
    ));
    let mut edit = TextEdit::new("[Image #1] [Image #1]");
    // Select only first `[Image #1]` (0..10): second remains intact -> keeps attachment.
    edit.set_selection(0, 10);
    assert!(draft.delete_mention(&mut edit, true));
    assert_eq!(draft.attachments.len(), 1);
    assert_eq!(edit.text, " [Image #1]");
}

fn click(rt: &mut Runtime<State>, key: &str) {
    rt.frame(0.0);
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
}

#[test]
fn syncs_picker_across_clipboard_paste_queued_edit_keep_text_chip_remove_and_closed_drop() {
    // 1. `@` open + clipboard image paste closes the stale picker and unblocks Enter/send.
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rune::clipboard::{ClipboardContent, ClipboardImage};

        let mut rt = runtime();
        let (cmd_tx, cmd_rx) = bounded(2);
        rt.state.commands = Some(cmd_tx);
        rt.paste("@");
        rt.frame(0.0);
        assert!(rt.state.composer.picker.open());

        let png = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
        ];
        let content = ClipboardContent::default()
            .with_image(ClipboardImage::from_png(png.as_slice()).unwrap());
        rt.update(|s, tx| {
            let prev_wake = s.wake.clone();
            let (wake_tx, wake_rx) = std::sync::mpsc::channel();
            s.wake = Arc::new(move || {
                let _ = wake_tx.send(());
            });
            assert!(crate::composer::device::paste(s, &content));
            crate::composer::device::poll(s, tx);
            while s.composer.device.busy() {
                wake_rx
                    .recv_timeout(std::time::Duration::from_secs(3))
                    .unwrap();
                crate::composer::device::poll(s, tx);
            }
            s.wake = prev_wake;
        });
        assert_eq!(rt.state.draft.text, "@[Image #1]");
        assert!(!rt.state.composer.picker.open());
        assert!(!rt.state.composer.picker.blocks_send());
        assert!(crate::composer::can_send(&rt.state));
        press(&mut rt, Key::Enter, Mods::default());
        let Command::Prompt(sent) = cmd_rx.try_recv().unwrap() else {
            panic!("expected Enter after clipboard image paste to send prompt");
        };
        assert_eq!(sent.text, "@[Image #1]");
        assert_eq!(sent.files.len(), 1);
        assert_eq!(
            sent.files[0].mention,
            Some(Mention {
                start: 1,
                end: 11,
                text: "[Image #1]".into(),
            })
        );
        drop(cmd_rx);
    }

    // 2. Queued/past edit with identical `check @photo`, `keep-draft-text`, real chip removal,
    //    and closed-picker drop/remove all stay in sync without extra reads or waking closed `@`.
    let mut rt = runtime();
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "ws-sync".into();
    backend.session = "ses-sync".into();
    backend.session_directory = Some("/repo".into());

    let has_media = |s: &State| {
        s.composer
            .picker
            .entries
            .iter()
            .any(|item| matches!(item, Item::Media(_)))
    };

    rt.update(|s, _| {
        s.composer.picker.bind(backend);
        s.composer.picker.set_attachments_supported(true);
        s.composer
            .draft
            .attachments
            .push(media_device("photo.png", "image/png", b"OLD", None));
        s.draft.replace_text("check @photo");
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(s.composer.picker.open() && has_media(s));
        s.composer.picker.mentions.file_read = None;

        // Replace draft with an empty queued/past prompt sharing the exact `check @photo` suffix.
        s.composer.draft = Default::default();
        s.draft.replace_text("check @photo");
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(s.composer.picker.open() && !has_media(s));
        assert!(s.composer.picker.mentions.file_read.is_none());

        // Add media while `@photo` is open (isolated update -> zero network read).
        s.composer
            .draft
            .attachments
            .push(media_device("photo.png", "image/png", b"NEW", None));
        s.composer
            .picker
            .draft_updated(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(has_media(s) && s.composer.picker.mentions.file_read.is_none());
    });

    // Click the real chip remove button while `@photo` is open.
    click(&mut rt, "remove-0");
    assert!(rt.state.composer.draft.attachments.is_empty());
    assert!(rt.state.composer.picker.open() && !has_media(&rt.state));
    assert!(rt.state.composer.picker.mentions.file_read.is_none());

    // Click real `keep-draft-text` with missing parts + intact `kept.png` while `@kept` is open.
    rt.update(|s, _| {
        s.composer.attachments_missing = true;
        s.composer
            .draft
            .attachments
            .push(media_device("kept.png", "image/png", b"KEPT", None));
        s.draft.replace_text("@kept");
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(s.composer.picker.open() && has_media(s));
        s.composer.picker.mentions.file_read = None;
    });
    click(&mut rt, "keep-draft-text");
    assert!(!rt.state.composer.attachments_missing);
    assert!(rt.state.composer.draft.attachments.is_empty());
    assert!(rt.state.composer.picker.open() && !has_media(&rt.state));
    assert!(rt.state.composer.picker.mentions.file_read.is_none());

    // When `@photo` is closed, isolated attachment addition and real chip removal never wake it.
    rt.update(|s, _| {
        s.draft.replace_text("check @photo");
        s.composer.picker.reset();
        s.composer
            .draft
            .attachments
            .push(media_device("photo.png", "image/png", b"CLOSED", None));
        s.composer
            .picker
            .draft_updated(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(!s.composer.picker.open() && s.composer.picker.mentions.file_read.is_none());
    });
    click(&mut rt, "remove-0");
    assert!(rt.state.composer.draft.attachments.is_empty());
    assert!(!rt.state.composer.picker.open());
    assert!(rt.state.composer.picker.mentions.file_read.is_none());
}
