use super::*;

fn command(name: &str) -> Item {
    Item::Command(Named {
        id: name.into(),
        name: name.into(),
        description: String::new(),
        primary: false,
        model: None,
    })
}

#[test]
fn stale_entries_scope_cannot_activate_after_refresh_reset_or_replacement() {
    let mut picker = Picker::default();
    picker.entries = vec![command("a"), command("b")];
    let first = picker.entries_scope();
    assert!(picker.same_entries(&first));
    assert!(picker.activate(1, &first));
    assert_eq!(picker.selected, 1);

    // Replacing the picker with Default::default() must not collide with an earlier scope.
    picker = Picker::default();
    picker.entries = vec![command("a"), command("b")];
    assert!(!picker.same_entries(&first));
    assert!(!picker.activate(1, &first));
    assert_eq!(picker.selected, 0);

    let replaced = picker.entries_scope();
    assert!(picker.same_entries(&replaced));
    picker.current = Some((Query::Command(0..1), String::new()));
    picker.add_test_command("a");
    picker.add_test_command("b");
    picker.refresh_entries();
    assert!(!picker.same_entries(&replaced));
    assert!(!picker.activate(1, &replaced));

    let refreshed = picker.entries_scope();
    assert!(picker.same_entries(&refreshed));
    assert!(picker.activate(1, &refreshed));
    assert_eq!(picker.selected, 1);

    picker.reset();
    assert!(!picker.same_entries(&refreshed));
    assert!(!picker.activate(0, &refreshed));
}

#[test]
fn query_aba_binding_aba_and_stale_manual_scroll_are_rejected() {
    let reads = Reads::default();
    let wake: Waker = std::sync::Arc::new(|| {});
    let mut picker = Picker::default();
    picker.add_test_command("deploy");
    picker.add_test_command("doctor");

    let mut edit = TextEdit::new("/dep");
    edit.set_caret(4);
    picker.changed(&edit, &Draft::default(), &reads, &wake);
    let first_entries = picker.entries_scope();
    let stale_scroll = picker.on_manual_scroll();

    // Text/query A -> B -> A rotates both entries_scope and manual-scroll reveal owner.
    edit = TextEdit::new("/doc");
    edit.set_caret(4);
    picker.changed(&edit, &Draft::default(), &reads, &wake);
    edit = TextEdit::new("/dep");
    edit.set_caret(4);
    picker.changed(&edit, &Draft::default(), &reads, &wake);
    let returned_entries = picker.entries_scope();
    assert!(!Rc::ptr_eq(&first_entries, &returned_entries));
    assert!(!picker.same_entries(&first_entries));
    assert!(!picker.activate(0, &first_entries));

    // A stale scroll callback from the earlier query cannot flip the current query to Manual.
    stale_scroll(ManualScroll::WheelInput);
    assert!(matches!(picker.reveal.get(), Reveal::Reset));

    // Same-length query change without `changed()` must be rejected by `choose()` for commands too.
    let mut mutated = TextEdit::new("/xyz");
    mutated.set_caret(4);
    let mut draft = Draft::default();
    assert!(!picker.choose(&mut mutated, &mut draft, 0, false, false));
    assert_eq!(mutated.text, "/xyz");

    // Conversation binding A -> B -> A rotates binding_scope.
    let mut b1 = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    b1.workspace = "ws".into();
    b1.session = "ses_1".into();
    let mut b2 = b1.clone();
    b2.session = "ses_2".into();

    picker.bind(b1.clone());
    let bind_a1 = picker.binding_scope();
    picker.bind(b2);
    let bind_b = picker.binding_scope();
    picker.bind(b1);
    let bind_a2 = picker.binding_scope();
    assert!(!Rc::ptr_eq(&bind_a1, &bind_b));
    assert!(!Rc::ptr_eq(&bind_a1, &bind_a2));
}

#[test]
fn closed_lookup_releases_loading_without_disturbing_replacement_and_unchanged_query_stays_valid() {
    let reads = Reads::default();
    let wake: Waker = std::sync::Arc::new(|| {});
    let mut tx = Tx::default();
    let mut picker = Picker::default();
    let mut edit = TextEdit::new("/dep");
    edit.set_caret(4);
    picker.add_test_command("deploy");
    picker.changed(&edit, &Draft::default(), &reads, &wake);
    let scope_before = picker.entries_scope();

    // Legitimate unchanged-query re-notification preserves entries_scope and allows choose().
    picker.changed(&edit, &Draft::default(), &reads, &wake);
    assert!(picker.same_entries(&scope_before));

    // A closed-empty command lookup clears loading and reports error instead of wedging forever.
    let (cancel1, _cancelled1) = codenomad_client::bounded(1);
    let (out1, replies1) = codenomad_client::bounded(1);
    picker.commands.read = Some(lookup::Read {
        _cancel: cancel1,
        replies: replies1,
    });
    assert!(picker.loading());
    drop(out1);
    assert!(picker.poll(&reads, &wake, &mut tx));
    assert!(!picker.loading());
    assert!(picker.error());

    // Replacing an in-flight read isolates the new read from the old sender dropping.
    let (cancel_old, _cancelled_old) = codenomad_client::bounded(1);
    let (out_old, replies_old) = codenomad_client::bounded(1);
    picker.commands.read = Some(lookup::Read {
        _cancel: cancel_old,
        replies: replies_old,
    });
    let (cancel_new, _cancelled_new) = codenomad_client::bounded(1);
    let (_out_new, replies_new) = codenomad_client::bounded(1);
    picker.commands.read = Some(lookup::Read {
        _cancel: cancel_new,
        replies: replies_new,
    });
    drop(out_old);
    assert!(!picker.poll(&reads, &wake, &mut tx));
    assert!(picker.loading());

    // Legitimate command choose still succeeds on matching text and caret.
    let mut draft = Draft::default();
    assert!(picker.choose(&mut edit, &mut draft, 0, false, false));
    assert_eq!(edit.text, "/deploy ");
}
