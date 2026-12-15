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
