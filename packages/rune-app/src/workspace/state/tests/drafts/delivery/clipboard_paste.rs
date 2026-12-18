use super::super::*;

#[test]
fn a_late_clipboard_read_cannot_attach_to_another_conversation_in_the_same_tab() {
    use rune::{Mods, PhysicalInput, PhysicalKeyCode, clipboard::ClipboardContent};
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", "same")));
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.phase = Phase::Ready;
    s.draft = TextEdit::new("same");
    s.composer.picker.set_attachments_supported(true);
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.focus("composer", false));
    let paste = |rt: &mut rune::Runtime<State>| {
        rt.physical_input(PhysicalInput::Key {
            key: PhysicalKeyCode::KeyV,
            mods: Mods {
                cmd: true,
                ctrl: !cfg!(target_os = "macos"),
                ..Mods::default()
            },
            pressed: true,
            repeat: false,
            text: None,
            consumed_mods: Mods::default(),
        });
        rt.frame(0.0);
    };
    paste(&mut rt);
    assert!(rt.state.composer.device.busy());
    rt.update(|s, tx| {
        let ui = s.workspace.as_mut().unwrap();
        let Tab::Workspace(saved) = &mut ui.entries[0].saved else {
            panic!("workspace")
        };
        saved.drafts.insert("beta".into(), "same".into());
        s.draft = TextEdit::new(bound(s, &backend("beta")));
        s.show_chat();
        s.composer.picker.set_attachments_supported(true);
        tx.focus("composer", false);
    });
    let clipboard = rune::clipboard::memory();
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
    ];
    let image = rune::clipboard::ClipboardImage::from_png(png.as_slice()).unwrap();
    clipboard.set_content(ClipboardContent::default().with_image(image));
    rt.use_clipboard(&clipboard);
    rt.frame(0.0);
    rt.frame(0.0);
    assert_eq!(active_session(&rt.state), Some("beta"));
    assert!(!rt.state.composer.device.busy());
    assert!(rt.state.composer.draft.attachments.is_empty());
    clipboard.set_text("still editing B");
    paste(&mut rt);
    rt.frame(0.0);
    assert!(rt.state.draft.text.contains("still editing B"));
}

#[test]
fn an_image_pasted_from_the_field_menu_is_attached() {
    use rune::clipboard::{ClipboardContent, ClipboardImage};
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", "")));
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.phase = Phase::Ready;
    s.composer.picker.set_attachments_supported(true);
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.0);
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
    ];
    let image = ClipboardImage::from_png(png.as_slice()).unwrap();
    let clipboard = rune::clipboard::memory();
    clipboard.set_content(ClipboardContent::default().with_image(image.clone()));
    rt.use_clipboard(&clipboard);
    // The Android selection toolbar's Paste runs the field menu's paste: a targeted clipboard
    // read answered through the composer's paste hook, not the Ctrl+V read.
    rt.update(|_, tx| tx.request_paste());
    for _ in 0..200 {
        rt.frame(0.0);
        rt.update(|s, tx| {
            crate::composer::device::poll(s, tx);
        });
        if !rt.state.composer.device.busy() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let attachments = &rt.state.composer.draft.attachments;
    assert_eq!(attachments.len(), 1, "{attachments:?}");
    let crate::composer::draft::Attachment::Device {
        name,
        mime,
        bytes,
        token,
    } = &attachments[0]
    else {
        panic!("{attachments:?}")
    };
    assert_eq!(
        (name.as_str(), mime.as_str()),
        ("clipboard.png", "image/png")
    );
    assert_eq!(&bytes[..], image.png());
    assert_eq!(token.as_deref(), Some("[Image #1]"));
    assert_eq!(rt.state.draft.text, "[Image #1]");
}

#[test]
fn each_pasted_image_inserts_the_next_image_marker_at_the_caret() {
    use rune::clipboard::{ClipboardContent, ClipboardImage};
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", "")));
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.phase = Phase::Ready;
    // A marker typed by hand still counts, as in Solid.
    s.draft = TextEdit::new("see [image # 2] and ");
    s.composer.picker.set_attachments_supported(true);
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.0);
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
    ];
    let clipboard = rune::clipboard::memory();
    clipboard.set_content(
        ClipboardContent::default().with_image(ClipboardImage::from_png(png.as_slice()).unwrap()),
    );
    rt.use_clipboard(&clipboard);
    for expected in [
        "see [image # 2] and [Image #3]",
        "see [image # 2] and [Image #3][Image #4]",
    ] {
        rt.update(|s, tx| {
            let end = s.draft.text.len();
            s.draft.set_selection(end, end);
            tx.request_paste();
        });
        for _ in 0..200 {
            rt.frame(0.0);
            rt.update(|s, tx| {
                crate::composer::device::poll(s, tx);
            });
            if !rt.state.composer.device.busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(rt.state.draft.text, expected);
    }
    // Removing an image's chip removes its marker.
    rt.update(|s, _| s.composer.draft.remove(&mut s.draft, 0));
    assert_eq!(rt.state.draft.text, "see [image # 2] and [Image #4]");
}

#[test]
fn rich_text_paste_with_bitmap_ignores_image_and_preserves_unconfirmed_on_identical_text() {
    use rune::clipboard::{ClipboardContent, ClipboardImage};
    let mut png = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
    ];
    png.resize(crate::composer::draft::MAX_FILE + 1, 0);
    let image = ClipboardImage::from_png(png.as_slice()).unwrap();
    assert!(image.png().len() > crate::composer::draft::MAX_FILE);
    let long = "line\n".repeat(8);
    // (draft before, selected, caption, resulting draft)
    let cases = [
        ("", false, "caption", "caption"),
        ("same", true, "same", "same"),
        ("", false, "first\r\nsecond", "first\nsecond"),
        ("", false, long.as_str(), "[pasted #1]"),
    ];
    for (before, select, caption, after) in cases {
        let mut s = init();
        let mut ui = Ui::new();
        ui.ready = true;
        ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", before)));
        ui.entries[0].binding = Some(backend("alpha"));
        s.workspace = Some(ui);
        s.phase = Phase::Ready;
        s.draft = TextEdit::new(before);
        if select {
            s.draft.set_selection(0, before.len());
            // A restored, unconfirmed prompt: an edit would stop its confirmation clearing it.
            s.composer.restore_unconfirmed(
                crate::composer::UnconfirmedPrompt::with_restored_draft(
                    "msg_same".into(),
                    TextEdit::new(before),
                    Default::default(),
                ),
            );
            assert!(!s.composer.unconfirmed_state().unwrap().is_edited());
        }
        s.composer.picker.set_attachments_supported(true);
        let mut rt = runtime(s);
        rt.update(|_, tx| tx.focus("composer", false));
        rt.frame(0.0);
        let clipboard = rune::clipboard::memory();
        clipboard.set_content(ClipboardContent::from(caption).with_image(image.clone()));
        rt.use_clipboard(&clipboard);
        rt.update(|_, tx| tx.request_paste());
        for _ in 0..5 {
            rt.frame(0.0);
        }
        assert_eq!(rt.state.draft.text, after, "{caption:?}");
        if select {
            let unconfirmed = rt.state.composer.unconfirmed_state().unwrap();
            assert!(
                !unconfirmed.is_edited(),
                "an identical caption is not an edit"
            );
        }
        assert!(
            !rt.state.composer.device.busy(),
            "{caption:?}: nothing was queued"
        );
        assert!(
            !rt.state
                .composer
                .draft
                .attachments
                .iter()
                .any(|a| matches!(a, crate::composer::draft::Attachment::Device { .. })),
            "{caption:?}"
        );
        assert!(
            rt.state.composer.device.notice.is_none(),
            "{caption:?}: bitmap beside text must not raise a device notice"
        );
    }
}

#[test]
fn an_oversized_image_pasted_alone_raises_notice_until_the_next_edit() {
    use rune::clipboard::{ClipboardContent, ClipboardImage};
    let mut png = vec![
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
    ];
    png.resize(crate::composer::draft::MAX_FILE + 1, 0);
    let image = ClipboardImage::from_png(png.as_slice()).unwrap();
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", "")));
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.phase = Phase::Ready;
    s.composer.picker.set_attachments_supported(true);
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.0);
    let clipboard = rune::clipboard::memory();
    clipboard.set_content(ClipboardContent::default().with_image(image));
    rt.use_clipboard(&clipboard);
    rt.update(|_, tx| tx.request_paste());
    for _ in 0..5 {
        rt.frame(0.0);
    }
    assert!(!rt.state.composer.device.busy());
    assert!(rt.state.composer.draft.attachments.is_empty());
    assert!(rt.state.composer.device.notice.is_some());
    rt.update(|s, tx| {
        s.draft.insert("!");
        crate::composer::view::changed(s, tx);
    });
    assert!(rt.state.composer.device.notice.is_none());
}

#[test]
fn a_pasted_image_and_caption_do_not_hold_an_earlier_notice() {
    use rune::clipboard::{ClipboardContent, ClipboardImage};
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", "")));
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.phase = Phase::Ready;
    s.composer.picker.set_attachments_supported(true);
    // Earlier device work is still running, so the new image keeps this older notice.
    s.composer.device.choosing = true;
    s.composer.device.notice = Some("earlier".into());
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.0);
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
    ];
    let image = ClipboardImage::from_png(png.as_slice()).unwrap();
    let clipboard = rune::clipboard::memory();
    clipboard.set_content(ClipboardContent::from("caption").with_image(image));
    rt.use_clipboard(&clipboard);
    rt.update(|_, tx| tx.request_paste());
    for _ in 0..5 {
        rt.frame(0.0);
    }
    assert_eq!(rt.state.draft.text, "caption");
    assert_eq!(rt.state.composer.device.notice, None);
}

#[test]
fn a_pasted_image_alone_clears_an_earlier_notice() {
    use rune::clipboard::{ClipboardContent, ClipboardImage};
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", "")));
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.phase = Phase::Ready;
    s.composer.picker.set_attachments_supported(true);
    s.composer.device.notice = Some("earlier".into());
    let mut rt = runtime(s);
    rt.update(|_, tx| tx.focus("composer", false));
    rt.frame(0.0);
    let png = [
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
    ];
    let image = ClipboardImage::from_png(png.as_slice()).unwrap();
    let clipboard = rune::clipboard::memory();
    clipboard.set_content(ClipboardContent::default().with_image(image));
    rt.use_clipboard(&clipboard);
    rt.update(|_, tx| tx.request_paste());
    for _ in 0..5 {
        rt.frame(0.0);
    }
    assert!(rt.state.composer.device.busy(), "the image is queued");
    assert_eq!(rt.state.composer.device.notice, None);
}
