use super::super::{Choice, ChoiceValue, Document, Operation};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn notification_routes_do_not_read_an_invalidated_document() {
    let mut document = Document {
        snapshot: Some(json!({"settings":{"osNotificationsAllowWhenVisible":true}})),
        ..Document::default()
    };
    assert!(document.confirmed().is_some());
    document.invalidate();
    assert!(document.confirmed().is_none());
}

#[test]
fn dedicated_error_choices_do_not_emit_generic_save_notification() {
    let unchanged = json!({"settings":{"hotkeyOverrides":{"file-save":[]}}});
    for (choice, value) in [
        (Choice::Contrast, ChoiceValue::Text("on")),
        (
            Choice::NewConversationPermissions,
            ChoiceValue::Text("manual"),
        ),
        (
            Choice::Shortcut("close-instance"),
            ChoiceValue::Shortcut(json!([])),
        ),
        (Choice::ShortcutReset, ChoiceValue::Shortcut(Value::Null)),
        (Choice::UpdateFeed, ChoiceValue::Text("stable")),
    ] {
        let mut document = Document::default();
        document.write.requested.insert(choice, value.clone());
        let sent = BTreeMap::from([(choice, value)]);
        document.settle(
            Operation::Write(sent),
            false,
            Some(unchanged.clone()),
            true,
            0,
            false,
            false,
        );
        assert!(document.choice_failed(choice));
        assert!(!document.take_notification_failure());
    }
    let mut document = Document::default();
    let value = ChoiceValue::Text("fr");
    document
        .write
        .requested
        .insert(Choice::Locale, value.clone());
    let sent = BTreeMap::from([(Choice::Locale, value)]);
    document.settle(
        Operation::Write(sent),
        false,
        Some(unchanged),
        true,
        0,
        false,
        false,
    );
    assert!(document.choice_failed(Choice::Locale));
    assert!(document.take_notification_failure());

    // A 200 PATCH response revoked before poll() consumes it defers settlement to the follow-up GET.
    let mut document = Document::default();
    let value = ChoiceValue::Text("fr");
    document
        .write
        .requested
        .insert(Choice::Locale, value.clone());
    document.mark_transport_lost();
    document.invalidate();
    let sent = BTreeMap::from([(Choice::Locale, value)]);
    document.settle(Operation::Write(sent), false, None, true, 0, true, false);
    assert!(!document.choice_failed(Choice::Locale));
    assert!(!document.take_notification_failure());
    document.read.queued = false;
    let epoch = document.transport_epoch;
    document.settle(
        Operation::Read {
            retry: BTreeSet::new(),
        },
        false,
        Some(json!({"settings":{"locale":"fr"}})),
        true,
        epoch,
        false,
        false,
    );
    assert!(!document.choice_failed(Choice::Locale));
    assert!(!document.take_notification_failure());
}
