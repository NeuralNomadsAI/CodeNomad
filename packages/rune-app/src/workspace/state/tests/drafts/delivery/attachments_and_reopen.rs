use super::super::*;

#[test]
fn same_session_reload_does_not_mark_literal_text_as_missing_files() {
    let mut s = draft_state();
    let b = backend("ses_literal");
    bound(&mut s, &b);
    s.draft = TextEdit::new("@./example.txt");
    let end = s.draft.text.len();
    crate::composer::literal::restore(&mut s.draft, std::slice::from_ref(&(0..end)));
    capture(&mut s);

    assert!(s.composer.draft.attachments.is_empty());
    assert!(!s.composer.attachments_missing);
    assert_eq!(bound(&mut s, &b), "@./example.txt");
    assert!(!s.composer.attachments_missing);
}

#[test]
fn switching_conversation_restores_the_exact_device_bytes() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry(
        "tab-0".into(),
        Tab::Workspace(workspace("alpha", "read it")),
    );
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.draft = TextEdit::new("read it");
    let file = crate::composer::draft::Attachment::Device {
        name: "device.txt".into(),
        mime: "text/plain".into(),
        bytes: std::sync::Arc::from(b"device bytes".as_slice()),
        token: None,
    };
    assert!(s.composer.draft.attach(file.clone()));
    s.draft = TextEdit::new(bound(&mut s, &backend("beta")));
    assert!(s.composer.draft.attachments.is_empty());
    s.draft = TextEdit::new(bound(&mut s, &backend("alpha")));
    assert_eq!(s.draft.text, "read it");
    assert_eq!(s.composer.draft.attachments, [file]);
    assert!(!s.composer.attachments_missing);
}

#[test]
fn retained_empty_device_files_consume_the_window_file_budget() {
    use crate::composer::draft::{Attachment, MAX_FILES};
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", "")));
    ui.entries[0].binding = Some(backend("alpha"));
    let mut other = workspace("beta", "");
    other.folder = "/different".into();
    let mut item = entry("tab-1".into(), Tab::Workspace(other));
    item.binding = Some(backend("beta"));
    ui.entries.push(item);
    s.workspace = Some(ui);
    let empty = Attachment::Device {
        name: "empty.txt".into(),
        mime: "text/plain".into(),
        bytes: std::sync::Arc::from([]),
        token: None,
    };
    for i in 0..crate::workspace::MAX_DRAFTS {
        let session = format!("retained-{i}");
        bound(&mut s, &backend(&session));
        for _ in 0..MAX_FILES {
            assert!(s.composer.draft.attach(empty.clone()));
            assert!(attachment_draft_admissible(&s));
        }
        capture(&mut s);
    }
    s.workspace.as_mut().unwrap().active = 1;
    s.composer = Default::default();
    bound(&mut s, &backend("beta"));
    assert!(s.composer.draft.attach(empty));
    assert!(!attachment_draft_admissible(&s));
}

#[test]
fn oversized_inline_edit_keeps_the_last_valid_draft_and_the_same_tab_sibling() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    let mut saved = workspace("alpha", "last valid version");
    saved.drafts.insert("beta".into(), "other draft".into());
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(saved));
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.phase = Phase::Ready;
    s.draft = TextEdit::new("last valid version");
    let mut rt = runtime(s);
    rt.frame(0.0);
    let (x, y) = rt.find("composer").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    let long = "🦀".repeat(crate::workspace::MAX_DRAFT / 2 + 1);
    rt.update(|s, tx| {
        s.draft.paste(&long);
        draft_changed(s, tx);
    });
    rt.update(|s, _| {
        assert!(s.draft.text.contains(&long));
        let ui = s.workspace.as_ref().unwrap();
        assert_eq!(crate::workspace::status(s), Some("rune.save_error"));
        assert!(crate::workspace::state::tabs::close_blocked(s, 0));
        let snapshot =
            crate::workspace::decode(&crate::workspace::encode(&ui.snapshot()).unwrap()).unwrap();
        assert!(matches!(&snapshot.tabs[0], Tab::Workspace(tab) if
            tab.drafts["alpha"] == "last valid version" && tab.drafts["beta"] == "other draft"));
        s.draft = TextEdit::new(bound(s, &backend("beta")));
        assert_eq!(s.draft.text, "other draft");
        s.draft = TextEdit::new(bound(s, &backend("alpha")));
        assert!(s.draft.text.contains(&long));
        s.draft = TextEdit::new("small again");
        capture(s);
        assert_eq!(crate::workspace::status(s), None);
    });
}

#[test]
fn reopening_a_saved_draft_without_its_files_blocks_every_send() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", "")));
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.draft = TextEdit::new("from the attached file");
    s.composer.attachments_missing = true;
    capture(&mut s);
    let bytes = crate::workspace::encode(&s.workspace.as_ref().unwrap().snapshot()).unwrap();

    let mut restored = init();
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::decode(&bytes).unwrap());
    ui.ready = true;
    restored.workspace = Some(ui);
    restored.draft = TextEdit::new(bound(&mut restored, &backend("alpha")));
    restored.composer.picker.set_attachments_supported(true);
    restored.phase = Phase::Ready;
    let (out, commands) = bounded(1);
    restored.commands = Some(out);
    let mut rt = runtime(restored);
    rt.update(crate::send);
    rt.frame(0.0);
    assert!(rt.state.composer.attachments_missing);
    assert!(!crate::composer::can_send(&rt.state));
    assert!(commands.try_recv().is_err());
    assert_eq!(rt.state.draft.text, "from the attached file");
    assert!(rt.find("keep-draft-text").is_some());
    rt.update(|s, tx| {
        s.composer
            .draft
            .attach(crate::composer::draft::Attachment::Path(
                "./other.txt".into(),
            ));
        s.draft = TextEdit::new(bound(s, &backend("alpha")));
        s.composer.picker.set_attachments_supported(true);
        crate::send(s, tx);
    });
    assert!(rt.state.composer.attachments_missing);
    assert!(commands.try_recv().is_err());
}

#[test]
fn attachment_only_drafts_reserve_a_slot_before_the_picker_can_attach() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    let mut saved = workspace("next", "");
    saved.attachment_drafts = (0..crate::workspace::MAX_DRAFTS)
        .map(|i| format!("old-{i}"))
        .collect();
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(saved));
    ui.entries[0].binding = Some(backend("next"));
    s.workspace = Some(ui);
    assert!(!attachment_draft_admissible(&s));
    s.draft = TextEdit::new("a plain draft still saves");
    capture(&mut s);
    assert!(crate::workspace::encode(&s.workspace.as_ref().unwrap().snapshot()).is_ok());
}

#[test]
fn reopening_a_draft_restores_its_project_reference_before_sending() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(workspace("alpha", "")));
    ui.entries[0].binding = Some(backend("alpha"));
    s.workspace = Some(ui);
    s.draft = TextEdit::new("read @./report.txt");
    let file = crate::composer::draft::Attachment::Project {
        name: "report.txt".into(),
        path: "./report.txt".into(),
        uri: "file:///fixture/report.txt".into(),
        directory: false,
    };
    s.composer.draft.attach(file.clone());
    capture(&mut s);
    s.draft = TextEdit::new(bound(&mut s, &backend("beta")));
    assert!(s.composer.draft.attachments.is_empty());
    let bytes = crate::workspace::encode(&s.workspace.as_ref().unwrap().snapshot()).unwrap();
    let mut restored = init();
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::decode(&bytes).unwrap());
    ui.ready = true;
    restored.workspace = Some(ui);
    restored.draft = TextEdit::new(bound(&mut restored, &backend("alpha")));
    assert_eq!(restored.composer.draft.attachments, [file]);
    assert!(!restored.composer.attachments_missing);
    restored.phase = Phase::Ready;
    let (sender, commands) = bounded(1);
    restored.commands = Some(sender);
    let mut rt = runtime(restored);
    rt.update(crate::send);
    assert!(commands.try_recv().is_err(), "wait for server capability");
    rt.update(|s, tx| {
        s.composer.picker.set_attachments_supported(true);
        crate::send(s, tx);
    });
    let crate::transport::Command::Prompt(prompt) = commands.try_recv().unwrap() else {
        panic!("native prompt");
    };
    assert_eq!(prompt.text, "read ./report.txt");
    assert_eq!(prompt.files.len(), 1);
    assert_eq!(prompt.files[0].uri, "file:///fixture/report.txt");
}
