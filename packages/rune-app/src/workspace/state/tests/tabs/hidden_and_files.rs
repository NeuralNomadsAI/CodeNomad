use super::super::*;

#[test]
fn files_follow_their_occurrence_through_tab_switches_and_hidden_stream_events() {
    use codenomad_client::{
        files::{Entry as File, EntryKind},
        transport::WorkspaceEvent,
    };
    fn files(s: &State, name: &str) -> crate::files::Ui {
        let mut b = backend("same-session");
        b.workspace = name.into();
        let mut ui = crate::files::Ui::new(b, "/fixture".into(), s.reads.clone(), s.wake.clone());
        ui.tree.activate(true);
        let read = ui.tree.take_refresh().pop().unwrap();
        assert!(ui.tree.complete(
            read,
            Ok(vec![File {
                path: name.into(),
                name: name.into(),
                kind: EntryKind::File,
                absolute_path: None,
                directory_identity: None,
                size: None,
                modified_at: None,
            }]),
            Ok
        ));
        ui.tree.select(name.into());
        ui.activate(false);
        ui
    }
    let mut s = init();
    s.phase = Phase::Ready;
    s.files = Some(files(&s, "alpha"));
    let (out, incoming) = bounded(64);
    s.incoming = Some(incoming);
    let mut ui = Ui::new();
    ui.ready = true;
    let mut other = init();
    other.phase = Phase::Ready;
    other.files = Some(files(&other, "beta"));
    let mut second = entry("tab-1".into(), Tab::Blank);
    second.cache = Some(Cache::take(&mut other));
    ui.entries.push(second);
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.update(|s, tx| select(s, "tab-1", tx));
    assert_eq!(
        rt.state.files.as_ref().unwrap().tree.selected(),
        Some("beta")
    );
    out.try_send(crate::transport::Event::Workspace(
        WorkspaceEvent::Stopped {
            workspace_id: "alpha".into(),
            deleted: false,
            temporary_retained: false,
        },
    ))
    .unwrap();
    rt.frame(0.1);
    let active = rt.state.files.as_ref().unwrap();
    assert!(!active.stopped);
    assert_eq!(active.tree.selected(), Some("beta"));
    rt.update(|s, tx| select(s, "tab-0", tx));
    let restored = rt.state.files.as_ref().unwrap();
    assert!(restored.stopped);
    assert_eq!(restored.tree.selected(), Some("alpha"));
    assert_eq!(restored.tree.rows()[0].entry.name, "alpha");
    rt.update(|s, tx| select(s, "tab-1", tx));
    rt.update(|s, tx| close(s, "tab-0", tx));
    assert_eq!(
        rt.state.files.as_ref().unwrap().tree.selected(),
        Some("beta")
    );
}

#[test]
fn a_follow_up_waiting_for_the_pipe_stays_with_its_hidden_tab() {
    use crate::transport::Command;
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("origin".into(), Tab::Workspace(workspace("ses_origin", "")));
    ui.entries[0].binding = Some(backend("ses_origin"));
    s.workspace = Some(ui);
    s.phase = Phase::Streaming;
    s.draft = TextEdit::new("Follow-up for the origin");
    let (commands, requests) = bounded(1);
    commands.try_send(Command::SyncInbox(1)).unwrap();
    s.commands = Some(commands);
    let mut rt = runtime(s);
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    rt.update(new_tab);
    assert!(matches!(requests.try_recv(), Ok(Command::SyncInbox(1))));

    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.1, tx);
    });
    let Command::Prompt(prompt) = requests.try_recv().unwrap() else {
        panic!("hidden conversation must submit its own follow-up");
    };
    assert_eq!(prompt.text, "Follow-up for the origin");
    assert!(requests.is_empty());
    assert!(!rt.state.composer.pending());
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(origin) = &snapshot.tabs[0] else {
        panic!("missing origin")
    };
    assert_eq!(
        Some(&origin.view.pending_prompts["ses_origin"].id),
        prompt.id.as_ref()
    );
}

#[test]
fn hidden_tab_drains_events_without_changing_active_conversation() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.draft = TextEdit::new("Active draft");
    let mut ui = Ui::new();
    ui.ready = true;
    let mut other = init();
    other.phase = Phase::Streaming;
    let (out, incoming) = bounded(64);
    other.incoming = Some(incoming);
    out.try_send(crate::transport::Event::Done).unwrap();
    let mut second = entry("tab-1".into(), Tab::Blank);
    second.cache = Some(Cache::take(&mut other));
    ui.entries.push(second);
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    assert!(rt.state.phase == Phase::Ready);
    assert_eq!(rt.state.draft.text, "Active draft");
    let hidden = rt.state.workspace.as_mut().unwrap().entries[1]
        .cache
        .take()
        .unwrap();
    let mut scratch = init();
    hidden.apply(&mut scratch);
    assert!(scratch.phase == Phase::Ready);
    assert!(scratch.incoming.as_ref().unwrap().try_recv().is_err());
}

#[test]
#[cfg(feature = "test-support")]
fn closing_active_or_cached_tab_keeps_a_draft_after_its_reader_closed() {
    let mut s = init();
    s.phase = Phase::Ready;
    let mut workspace = Ui::new();
    workspace.ready = true;
    let mut other = init();
    other.phase = Phase::Ready;
    let mut second = entry("tab-1".into(), Tab::Blank);
    second.cache = Some(Cache::take(&mut other));
    workspace.entries.push(second);
    s.workspace = Some(workspace);
    let mut files = crate::files::Ui::new(
        backend("draft-session"),
        "/fixture".into(),
        s.reads.clone(),
        s.wake.clone(),
    )
    .with_documents(s.documents.clone(), "tab-0".into());
    files.open("draft.txt".into());
    files.reader.scene(Ok(codenomad_client::files::Preview {
        workspace_id: "fixture".into(),
        path: "draft.txt".into(),
        bytes: b"original".to_vec(),
        version: Some("v1".into()),
    }));
    files.document.online(true);
    files.document.poll(&mut files.reader);
    let scope = files.document.scope();
    files.document.input(scope).replace_text("unsaved");
    files.document.changed(scope);
    files.close_reader();
    s.files = Some(files);
    let mut rt = runtime(s);
    rt.frame(0.0);
    rt.update(|s, tx| close(s, "tab-0", tx));
    assert_eq!(rt.state.workspace.as_ref().unwrap().entries.len(), 2);
    rt.update(|s, tx| select(s, "tab-1", tx));
    rt.update(|s, tx| close(s, "tab-0", tx));
    assert_eq!(rt.state.workspace.as_ref().unwrap().entries.len(), 2);
    rt.update(|s, tx| select(s, "tab-0", tx));
    rt.update(|s, _| s.files.as_mut().unwrap().open("draft.txt".into()));
    assert_eq!(
        rt.state.files.as_ref().unwrap().document.edit().text,
        "unsaved"
    );
}
