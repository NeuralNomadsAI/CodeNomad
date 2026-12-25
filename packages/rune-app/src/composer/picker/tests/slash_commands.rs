use super::super::lookup::{Read, Reply};
use super::*;
use crate::composer::draft::Attachment;
#[cfg(not(target_arch = "wasm32"))]
use crate::platform;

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
fn commands_matched_by_name_come_before_those_matched_by_description() {
    let mut rt = runtime();
    let mut release = named("release");
    release.description = "Commit and push".into();
    let commands = &mut rt.state.composer.picker.commands.items;
    commands.extend([release, named("telecom")].map(Item::Command));
    rt.paste("/com");
    rt.frame(0.0);
    let names: Vec<_> = rt
        .state
        .composer
        .picker
        .entries
        .iter()
        .map(Item::label)
        .collect();
    assert_eq!(names[..2], ["compact", "telecom"]);
    assert!(names[2..].contains(&"release"));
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
fn choosing_a_slash_prefix_preserves_the_existing_draft() {
    for (prefix, draft, command, key) in [
        ("/", "Why is this blue?", "btw", None),
        ("/btw", "Compare the two lamp renders", "btw", None),
        ("/bt", "Éclaircir 🦀", "btw", Some(Key::Enter)),
        ("/rev", "src/lib.rs", "review", Some(Key::Tab)),
        ("/rev", "  keep spacing", "review", Some(Key::Enter)),
    ] {
        let mut rt = runtime();
        let (sender, receiver) = bounded(1);
        rt.state.commands = Some(sender);
        rt.state.composer.picker.add_test_command("review");
        rt.paste(draft);
        rt.frame(0.0);
        press(&mut rt, Key::Home, Mods::default());
        rt.paste(prefix);
        rt.frame(0.0);
        if let Some(key) = key {
            press(&mut rt, key, Mods::default());
        } else {
            let (x, y) = rt.find(&item_key(0)).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
        }
        let inserted = format!("/{command} ");
        let tail = draft.strip_prefix(' ').unwrap_or(draft);
        assert_eq!(rt.state.draft.text, format!("{inserted}{tail}"));
        assert_eq!(rt.state.draft.range(), (inserted.len(), inserted.len()));
        assert!(!rt.state.composer.picker.open());
        assert!(receiver.try_recv().is_err());
    }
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
