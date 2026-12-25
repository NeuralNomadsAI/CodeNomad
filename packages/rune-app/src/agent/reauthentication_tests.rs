//! Nothing is answered after a reauthentication before it is read again.
use super::{Handle, Ui};
use crate::agent_api::{FormsSnapshot, Permission};

fn permission(sid: &str, id: &str) -> Permission {
    Permission {
        id: id.into(),
        session_id: sid.into(),
        action: "bash".into(),
        resources: vec!["ls".into()],
        message: String::new(),
        supported: true,
        save: vec![],
        can_save: false,
        tool: None,
        diff: None,
        detail: None,
        review_v2: false,
    }
}

#[test]
fn a_kept_permission_is_neither_denied_nor_allowed_before_its_read() {
    let mut ui = Ui::new(Handle::test_for_session("own"));
    ui.test_mark_ready();
    let (mine, theirs) = (permission("own", "mine"), permission("sub", "theirs"));
    ui.apply_permissions(Some(vec![mine.clone(), theirs.clone()]));

    ui.reauthenticate(Handle::test_for_session("own"), true);
    ui.online = true;
    for id in ["mine", "theirs"] {
        for decision in ["reject", "once"] {
            assert!(!ui.reply_permission(id.into(), decision), "{id} {decision}");
        }
    }
    assert!(ui.can_write_reason());

    // The conversation's own read does not cover another session's request.
    ui.permissions_lane.known = true;
    assert!(ui.can_reply_permission(&mine, "reject"));
    assert!(!ui.can_reply_permission(&theirs, "reject"));

    let mut listed = FormsSnapshot::complete(vec![]);
    listed.external_permissions_known = true;
    listed.external_permissions_complete = true;
    listed.external_permissions.push(theirs.clone());
    ui.apply_forms(Some(listed), None);
    ui.permissions_lane.known = true;
    assert!(ui.can_reply_permission(&theirs, "reject"));
}
