use super::*;

#[test]
fn late_deletion_only_releases_the_preview_on_the_originating_server() {
    let session = "ses_copy";
    for same_server in [false, true] {
        let mut s = draft_state();
        let original = s
            .workspace
            .as_ref()
            .unwrap()
            .active_binding()
            .unwrap()
            .clone();
        let deleted = session_deleted_hook(&s, session).unwrap();
        let target = if same_server {
            original
        } else {
            Backend::unauthenticated("http://127.0.0.1:8/").unwrap()
        };
        let mut saved = closed(session, "");
        saved.occurrence = 1;
        if !same_server {
            saved.server_id = Some("other-server".into());
        }
        let mut other = entry("other".into(), Tab::Workspace(saved));
        other.binding = Some(target.clone());
        let ui = s.workspace.as_mut().unwrap();
        ui.entries.push(other);
        ui.active = 1;
        s.screen.launcher_mut().unwrap().connection = Some(target);
        s.preview.owners.request(session, "main", "other", None);
        s.preview.sessions.insert(
            session.into(),
            crate::preview::SessionPreview::new("https://example.test/".into(), false),
        );

        deleted();
        crate::workspace::state::drafts::drain_window_deleted_sessions(&mut s);
        assert_eq!(s.preview.owners.get(session).is_some(), !same_server);
        assert_eq!(s.preview.sessions.contains_key(session), !same_server);
    }
}

#[test]
fn late_deletion_after_empty_composer_binding_preserves_recovered_draft() {
    let mut s = draft_state();
    let entry = &mut s.workspace.as_mut().unwrap().entries[0];
    s.screen.launcher_mut().unwrap().project = entry.project.clone();
    let Tab::Workspace(saved) = &mut entry.saved else {
        panic!("workspace");
    };
    saved.drafts.insert("ses_gone".into(), "unsent".into());
    s.show_launcher();

    assert!(s.no_session_composer_active());
    sync_no_session_draft(&mut s);
    let deleted = session_deleted_hook(&s, "ses_gone").unwrap();
    deleted();
    assert!(crate::workspace::state::drafts::drain_window_deleted_sessions(&mut s));
    sync_no_session_draft(&mut s);

    assert_eq!(
        bound_with_adopt(&mut s, &backend("ses_new"), true),
        "unsent"
    );
}

#[test]
fn cached_composer_preserves_edits_and_recovered_bundle_on_reactivation() {
    use crate::composer::draft::Attachment;

    for edited in [false, true] {
        let mut s = draft_state();
        let mut tx = rune::Tx::default();
        s.screen.launcher_mut().unwrap().project =
            s.workspace.as_ref().unwrap().entries[0].project.clone();
        bound(&mut s, &backend("ses_gone"));
        s.draft = TextEdit::new("unsent");
        let file = Attachment::Path("./notes.txt".into());
        assert!(s.composer.draft.attach(file.clone()));
        assert!(unselect_session(&mut s, "ses_gone"));
        s.draft = TextEdit::new("");
        s.composer = Default::default();
        s.show_launcher();
        assert!(s.no_session_composer_active());
        sync_no_session_draft(&mut s);
        if edited {
            s.draft = TextEdit::new("new input");
            draft_changed(&mut s, &mut tx);
        }

        let deleted = session_deleted_hook(&s, "ses_gone").unwrap();
        new_tab(&mut s, &mut tx);
        assert_eq!(s.workspace.as_ref().unwrap().active, 1);
        deleted();
        assert!(crate::workspace::state::drafts::drain_window_deleted_sessions(&mut s));
        select_index(&mut s, 0, &mut tx);
        sync_no_session_draft(&mut s);

        if edited {
            assert_eq!(s.draft.text, "new input");
            assert!(s.composer.draft.attachments.is_empty());
            s.draft = TextEdit::new(bound_with_adopt(&mut s, &backend("ses_first"), true));
            assert_eq!(s.draft.text, "new input");
            s.show_chat();
        } else {
            assert_eq!(s.draft.text, "unsent");
            assert_eq!(s.composer.draft.attachments, [file.clone()]);
        }
        assert_eq!(
            bound_with_adopt(&mut s, &backend("ses_new"), true),
            "unsent"
        );
        assert_eq!(s.composer.draft.attachments, [file]);
        assert!(!s.composer.attachments_missing);
    }
}

#[test]
fn missing_session_recovers_text_attachments_and_overflow_into_local_drafts() {
    use crate::composer::draft::Attachment;
    use crate::shell::notifications::Category;
    use crate::workspace::{
        NO_SESSION_DRAFT_ID, is_recovered_draft_id, is_uuid_recovered_draft_id,
    };

    let mut s = init();
    let mut l = crate::launcher::Launcher::fixture();
    l.connection = Some(backend(""));
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(l)),
    };
    let mut ui = Ui::new();
    ui.ready = true;
    let mut saved = workspace("ses_gone_1", "first draft");
    saved
        .drafts
        .insert("ses_gone_2".into(), "second draft".into());
    saved
        .drafts
        .insert("ses_existing".into(), "keep existing".into());
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(saved));
    ui.entries[0].binding = Some(backend("ses_gone_1"));
    s.workspace = Some(ui);
    s.draft = TextEdit::new("first latest");
    let device = Attachment::Device {
        name: "note.txt".into(),
        mime: "text/plain".into(),
        bytes: std::sync::Arc::from(b"payload".as_slice()),
        token: None,
    };
    let agent = Attachment::Agent("reviewer".into());
    assert!(s.composer.draft.attach(device.clone()));
    assert!(s.composer.draft.attach(agent.clone()));

    // Confirm ses_gone_1 missing: captures latest text + attachments and moves them to __no_session_draft__.
    assert!(unselect_missing(&mut s, "ses_gone_1"));
    let expected_toast = crate::strings::t("sessionState.cleanup.draftRecovered").to_owned();
    assert_eq!(
        s.notifications.queued_messages(),
        vec![(Category::Projects, expected_toast.clone())]
    );
    s.draft = TextEdit::new("");
    s.composer = Default::default();
    s.show_launcher();
    // Simulate launcher binding with empty session ID and verify capture() never wipes __no_session_draft__.
    s.workspace.as_mut().unwrap().entries[0].binding = Some(backend(""));
    capture(&mut s);

    let snap = s.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(after_first) = &snap.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert_eq!(after_first.active_session_id, None);
    assert!(!after_first.drafts.contains_key("ses_gone_1"));
    assert!(!after_first.attachment_drafts.contains("ses_gone_1"));
    assert!(!after_first.attachment_parts.contains_key("ses_gone_1"));
    assert_eq!(
        after_first
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("first latest")
    );
    assert!(after_first.attachment_drafts.contains(NO_SESSION_DRAFT_ID));

    // Confirm a second missing session: spills into strict UUID v4 __recovered_draft__<uuid>.
    assert!(recover_missing_session_draft(&mut s, "ses_gone_2"));
    assert!(!recover_missing_session_draft(&mut s, "ses_empty"));
    assert_eq!(
        s.notifications.queued_messages(),
        vec![
            (Category::Projects, expected_toast.clone()),
            (Category::Projects, expected_toast),
        ]
    );

    let snap = s.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(after_second) = &snap.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert!(!after_second.drafts.contains_key("ses_gone_2"));
    assert_eq!(
        after_second
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("first latest")
    );
    let recovered_keys: Vec<_> = after_second
        .drafts
        .keys()
        .filter(|id| is_recovered_draft_id(id))
        .cloned()
        .collect();
    assert_eq!(recovered_keys.len(), 1);
    assert!(is_uuid_recovered_draft_id(&recovered_keys[0]));
    assert!(!recovered_keys[0].contains("00000000-0000-4000-8000-"));
    assert_eq!(after_second.drafts[&recovered_keys[0]], "second draft");

    // Snapshot round-trip preserves both recovered slots cleanly with no dead session keys.
    let encoded = crate::workspace::encode(&snap).unwrap();
    let decoded = crate::workspace::decode(&encoded).unwrap();
    assert_eq!(decoded, snap);

    // Binding an existing session preserves its own draft and does NOT steal __no_session_draft__.
    assert_eq!(bound(&mut s, &backend("ses_existing")), "keep existing");
    let snap = s.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(still_waiting) = &snap.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert_eq!(
        still_waiting
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("first latest")
    );

    // Creating/adopting a new blank session restores text + device + agent attachments and promotes queued recovered draft.
    assert!(adopt_recovered_draft(&mut s, "ses_new_1"));
    s.draft = TextEdit::new(bound(&mut s, &backend("ses_new_1")));
    assert_eq!(s.draft.text, "first latest");
    assert_eq!(s.composer.draft.attachments, [device, agent]);
    assert!(!s.composer.attachments_missing);

    let snap = s.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(after_adopt_1) = &snap.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert_eq!(
        after_adopt_1
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("second draft")
    );
    assert!(
        after_adopt_1
            .drafts
            .keys()
            .all(|id| !is_recovered_draft_id(id))
    );

    // Next new blank session adopts the promoted second recovered draft, leaving zero recovered leftovers.
    assert!(adopt_recovered_draft(&mut s, "ses_new_2"));
    s.draft = TextEdit::new(bound(&mut s, &backend("ses_new_2")));
    assert_eq!(s.draft.text, "second draft");
    let snap = s.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(after_adopt_2) = &snap.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert!(!after_adopt_2.drafts.contains_key(NO_SESSION_DRAFT_ID));
    assert!(
        after_adopt_2
            .drafts
            .keys()
            .all(|id| !is_recovered_draft_id(id))
    );
}

#[test]
fn missing_session_recovers_undelivered_closed_draft_and_unselect_session_keeps_live_draft() {
    use crate::workspace::NO_SESSION_DRAFT_ID;

    let mut s = draft_state();
    s.workspace.as_mut().unwrap().closed = vec![closed("ses_closed_gone", "from closed tab")];
    reopen(&mut s);

    assert!(recover_missing_session_draft(&mut s, "ses_closed_gone"));
    let ui = s.workspace.as_ref().unwrap();
    assert!(
        ui.closed
            .iter()
            .all(|w| !w.drafts.contains_key("ses_closed_gone"))
    );
    let Tab::Workspace(saved) = &ui.entries[0].saved else {
        panic!("expected workspace tab");
    };
    assert!(!saved.drafts.contains_key("ses_closed_gone"));
    assert_eq!(
        saved.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("from closed tab")
    );

    // Manual unselect_session (close-session shortcut) keeps the draft under the live session ID.
    s.draft = TextEdit::new(bound(&mut s, &backend("ses_live")));
    s.draft = TextEdit::new("live draft");
    assert!(unselect_session(&mut s, "ses_live"));
    let Tab::Workspace(after_close) = &s.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace tab");
    };
    assert_eq!(after_close.active_session_id, None);
    assert_eq!(
        after_close.drafts.get("ses_live").map(String::as_str),
        Some("live draft")
    );
    assert_eq!(
        after_close
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("from closed tab")
    );
}

#[test]
fn cross_tab_recovery_preserves_closed_pending_and_independent_drafts_without_uuid_collision() {
    use crate::shell::notifications::Category;
    use crate::workspace::{
        NO_SESSION_DRAFT_ID, is_recovered_draft_id, is_uuid_recovered_draft_id,
    };

    // Setup: closed tab holds a draft for `ses_closed_only`, and a later closed tab cleared `ses_closed_cleared`.
    let mut s = draft_state();
    s.screen.launcher_mut().unwrap().connection = Some(backend(""));
    let mut c_old = closed("ses_closed_only", "closed draft preserved");
    c_old
        .drafts
        .insert("ses_closed_cleared".into(), "stale closed".into());
    let mut c_clear = closed("ses_other", "other");
    c_clear
        .drafts
        .insert("ses_closed_cleared".into(), "".into());
    s.workspace.as_mut().unwrap().closed = vec![c_old, c_clear];

    // Tab 0 (A) has no pending_drafts for `ses_closed_only`; Tab 1 (B) reopens and gets pending_drafts
    // plus an independent draft under `ses_sibling_indep`.
    {
        let Tab::Workspace(tab_a) = &mut s.workspace.as_mut().unwrap().entries[0].saved else {
            panic!("expected tab A");
        };
        tab_a.active_session_id = None;
        tab_a.drafts.insert("ses_alive".into(), "alive".into());
        tab_a
            .drafts
            .insert("ses_a_overflow".into(), "from A".into());
    }
    let mut tx = rune::Tx::default();
    new_tab(&mut s, &mut tx);
    opened(
        &mut s,
        &Project {
            id: "project-b".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    {
        let ui = s.workspace.as_mut().unwrap();
        let Tab::Workspace(tab_b) = &mut ui.entries[1].saved else {
            panic!("expected tab B");
        };
        tab_b
            .drafts
            .insert("ses_sibling_indep".into(), "independent B".into());
        tab_b
            .drafts
            .insert("ses_b_overflow".into(), "from B".into());
        // Switch back to Tab 0 (A) as the active tab receiving proof.
        ui.active = 0;
    }

    // 1. Tab A receives deletion for `ses_closed_cleared`: latest closed clear wins, 0 toasts.
    assert!(!recover_missing_session_draft(&mut s, "ses_closed_cleared"));
    assert!(s.notifications.queued_messages().is_empty());

    // 2. Tab A receives deletion for `ses_closed_only` (only Tab B had pending_drafts):
    // closed draft is recovered (NOT lost!), ui.closed is purged, Tab B's pending copy is cleaned.
    assert!(recover_missing_session_draft(&mut s, "ses_closed_only"));
    assert_eq!(s.notifications.queued_messages().len(), 1);
    assert_eq!(s.notifications.queued_messages()[0].0, Category::Projects);
    {
        let ui = s.workspace.as_ref().unwrap();
        assert!(
            ui.closed
                .iter()
                .all(|w| !w.drafts.contains_key("ses_closed_only"))
        );
        let Tab::Workspace(a) = &ui.entries[0].saved else {
            panic!("expected tab A");
        };
        let Tab::Workspace(b) = &ui.entries[1].saved else {
            panic!("expected tab B");
        };
        assert_eq!(
            a.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
            Some("closed draft preserved")
        );
        assert!(!b.drafts.contains_key("ses_closed_only"));
        assert!(!ui.entries[1].pending_drafts.contains("ses_closed_only"));
    }

    // 3. Tab A receives deletion for `ses_sibling_indep` (independent edit in Tab B):
    // Tab B's independent edit is preserved under a unique recovered UUID without dead ID leak.
    assert!(recover_missing_session_draft(&mut s, "ses_sibling_indep"));
    assert!(recover_missing_session_draft(&mut s, "ses_a_overflow"));
    assert!(recover_missing_session_draft(&mut s, "ses_b_overflow"));

    // 4. Close both Tab A and Tab B, then reopen the project: all 4 recovered drafts survive merge!
    let keys_before: Vec<String> = s
        .workspace
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .flat_map(|e| match &e.saved {
            Tab::Workspace(w) => w.drafts.keys().cloned().collect::<Vec<_>>(),
            Tab::Blank | Tab::SideCar(_) => Vec::new(),
        })
        .filter(|id| is_recovered_draft_id(id))
        .collect();
    assert_eq!(keys_before.len(), 3);
    assert!(keys_before.iter().all(|id| is_uuid_recovered_draft_id(id)));
    let unique: std::collections::HashSet<_> = keys_before.iter().collect();
    assert_eq!(
        unique.len(),
        3,
        "recovered UUIDs must never collide across tabs"
    );

    close(&mut s, "tab-0", &mut tx);
    // Closing tab-0 activates tab-1; clear any background restore job before closing tab-1.
    if let Some(l) = s.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut s, "tab-1", &mut tx);
    assert_eq!(s.workspace.as_ref().unwrap().entries.len(), 1);
    assert!(matches!(
        s.workspace.as_ref().unwrap().entries[0].saved,
        Tab::Blank
    ));
    reopen(&mut s);

    let snap = s.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(reopened) = &snap.tabs[0] else {
        panic!("expected reopened tab");
    };
    let mut values: Vec<&str> = reopened.drafts.values().map(String::as_str).collect();
    values.sort_unstable();
    assert!(values.contains(&"closed draft preserved"));
    assert!(values.contains(&"independent B"));
    assert!(values.contains(&"from A"));
    assert!(values.contains(&"from B"));
    assert!(!reopened.drafts.contains_key("ses_closed_only"));
    assert!(!reopened.drafts.contains_key("ses_sibling_indep"));
    assert!(!reopened.drafts.contains_key("ses_a_overflow"));
    assert!(!reopened.drafts.contains_key("ses_b_overflow"));
}

#[test]
fn deferred_active_chat_deletion_recovers_on_leave_and_direct_recovered_adopt_promotes_next() {
    use crate::workspace::{NO_SESSION_DRAFT_ID, RECOVERED_DRAFT_PREFIX, is_recovered_draft_id};

    let mut s = init();
    let mut l = crate::launcher::Launcher::fixture();
    l.connection = Some(backend(""));
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(l)),
    };
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry(
        "tab-0".into(),
        Tab::Workspace(workspace("ses_live_del", "initial")),
    );
    ui.entries[0].binding = Some(backend("ses_live_del"));
    s.workspace = Some(ui);
    s.show_chat();
    s.draft = TextEdit::new("typing when deleted");

    // Native deletion arrives while user is actively in chat: deferred until leaving.
    note_session_deleted(&mut s);
    let Tab::Workspace(mid) = &s.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace tab");
    };
    assert_eq!(mid.active_session_id.as_deref(), Some("ses_live_del"));
    assert!(!mid.drafts.contains_key(NO_SESSION_DRAFT_ID));

    // Leaving via unselect_session captures latest typing and immediately recovers it.
    assert!(unselect_session(&mut s, "ses_live_del"));
    let Tab::Workspace(after_leave) = &s.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace tab");
    };
    assert_eq!(after_leave.active_session_id, None);
    assert!(!after_leave.drafts.contains_key("ses_live_del"));
    assert_eq!(
        after_leave
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("typing when deleted")
    );

    // Direct adoption when __no_session_draft__ is empty promotes the next queued recovered draft.
    {
        let Tab::Workspace(saved) = &mut s.workspace.as_mut().unwrap().entries[0].saved else {
            panic!("expected workspace tab");
        };
        saved.drafts.remove(NO_SESSION_DRAFT_ID);
        saved.drafts.insert(
            format!("{RECOVERED_DRAFT_PREFIX}11111111-1111-4111-8111-111111111111"),
            "first queued".into(),
        );
        saved.drafts.insert(
            format!("{RECOVERED_DRAFT_PREFIX}22222222-2222-4222-8222-222222222222"),
            "second queued".into(),
        );
    }
    assert!(adopt_recovered_draft(&mut s, "ses_brand_new"));
    let Tab::Workspace(after_adopt) = &s.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace tab");
    };
    assert_eq!(
        after_adopt.drafts.get("ses_brand_new").map(String::as_str),
        Some("first queued")
    );
    assert_eq!(
        after_adopt
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("second queued")
    );
    assert!(
        after_adopt
            .drafts
            .keys()
            .all(|id| !is_recovered_draft_id(id))
    );
}

#[test]
fn sibling_clear_suppresses_restored_copy_project_promotion_avoids_collision_and_close_drains_delete()
 {
    use crate::workspace::{NO_SESSION_DRAFT_ID, RECOVERED_DRAFT_PREFIX};

    // 1. Restored snapshot has stale text in Tab A and explicit clear ("") in Tab B:
    // deleting the session must NOT resurrect Tab A's stale restored text.
    let mut s = draft_state();
    let mut tab_a_saved = closed("ses_cleared_res", "stale restored text");
    tab_a_saved.active_session_id = None;
    tab_a_saved
        .drafts
        .insert("ses_live_indep".into(), "live edited in A".into());
    let mut tab_b_saved = closed("ses_cleared_res", "");
    tab_b_saved.occurrence = 1;
    tab_b_saved.active_session_id = None;
    tab_b_saved
        .drafts
        .insert("ses_live_indep".into(), "".into());
    let snap = crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(tab_a_saved), Tab::Workspace(tab_b_saved)],
        active: Some(0),
    };
    let mut ui = Ui::new();
    ui.hydrate(snap);
    ui.ready = true;
    // Mark `ses_live_indep` as genuinely edited in Tab A after restore (not a stale restored copy).
    ui.entries[0].restored_drafts.remove("ses_live_indep");
    s.workspace = Some(ui);
    s.show_launcher();

    assert!(!recover_missing_session_draft(&mut s, "ses_cleared_res"));
    assert!(s.notifications.queued_messages().is_empty());
    assert!(recover_missing_session_draft(&mut s, "ses_live_indep"));
    assert_eq!(s.notifications.queued_messages().len(), 1);
    let Tab::Workspace(after_a) = &s.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected tab A");
    };
    assert_eq!(
        after_a.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("live edited in A")
    );
    assert!(!after_a.drafts.contains_key("ses_cleared_res"));

    // 2. Direct UUID adoption in Tab B when Tab A already holds __no_session_draft__:
    // Tab B must NOT promote its next UUID into __no_session_draft__, avoiding collision on reopen.
    let uuid_1 = format!("{RECOVERED_DRAFT_PREFIX}11111111-1111-4111-8111-111111111111");
    let uuid_2 = format!("{RECOVERED_DRAFT_PREFIX}22222222-2222-4222-8222-222222222222");
    {
        let ui = s.workspace.as_mut().unwrap();
        let Tab::Workspace(tab_b) = &mut ui.entries[1].saved else {
            panic!("expected tab B");
        };
        tab_b.drafts.insert(uuid_1.clone(), "b first".into());
        tab_b.drafts.insert(uuid_2.clone(), "b second".into());
        ui.active = 1;
    }
    assert!(adopt_recovered_draft(&mut s, "ses_new_b"));
    {
        let Tab::Workspace(tab_b) = &s.workspace.as_ref().unwrap().entries[1].saved else {
            panic!("expected tab B");
        };
        assert_eq!(
            tab_b.drafts.get("ses_new_b").map(String::as_str),
            Some("b first")
        );
        assert!(
            !tab_b.drafts.contains_key(NO_SESSION_DRAFT_ID),
            "must not occupy __no_session_draft__ when sibling tab A already holds it"
        );
        assert_eq!(
            tab_b.drafts.get(&uuid_2).map(String::as_str),
            Some("b second")
        );
    }

    // Closing both tabs and reopening preserves BOTH Tab A's __no_session_draft__ and Tab B's uuid_2!
    let mut tx = rune::Tx::default();
    close(&mut s, "tab-1", &mut tx);
    if let Some(l) = s.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut s, "tab-0", &mut tx);
    reopen(&mut s);
    let Tab::Workspace(merged) = &s.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected reopened tab");
    };
    assert_eq!(
        merged.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("live edited in A")
    );
    assert_eq!(
        merged.drafts.get(&uuid_2).map(String::as_str),
        Some("b second")
    );

    // 3. Closing an active tab when Event::SessionDeleted is queued in `incoming` (not yet polled)
    // drains the proof before dropping the cache and recovers the draft before pushing to `ui.closed`.
    let mut close_s = draft_state();
    close_s.draft = TextEdit::new(bound(&mut close_s, &backend("ses_queued_del")));
    close_s.show_chat();
    close_s.draft = TextEdit::new("unsent before close");
    let (ev_tx, ev_rx) = bounded(2);
    ev_tx
        .try_send(crate::transport::Event::SessionDeleted)
        .unwrap();
    close_s.incoming = Some(ev_rx);
    close(&mut close_s, "tab-0", &mut tx);
    let closed_entry = close_s
        .workspace
        .as_ref()
        .unwrap()
        .closed
        .last()
        .expect("closed tab recorded");
    assert!(!closed_entry.drafts.contains_key("ses_queued_del"));
    assert_eq!(
        closed_entry
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("unsent before close")
    );
}

#[test]
fn independent_sibling_edit_survives_restart_clear_oversized_attachment_close_deferral_and_adopt() {
    use crate::workspace::NO_SESSION_DRAFT_ID;

    // Tab A writes an independent draft, Tab B clears its own draft, app restarts:
    // deleting the session must recover Tab A's independent draft (never drop it).
    let mut s = draft_state();
    {
        let ui = s.workspace.as_mut().unwrap();
        let mut tab_a = closed("ses_indep_r3", "");
        tab_a.drafts.clear();
        tab_a.active_session_id = Some("ses_indep_r3".into());
        let mut tab_b = closed("ses_indep_r3", "");
        tab_b.drafts.clear();
        tab_b.occurrence = 1;
        tab_b.active_session_id = Some("ses_indep_r3".into());
        ui.entries = vec![
            entry("tab-0".into(), Tab::Workspace(tab_a)),
            entry("tab-1".into(), Tab::Workspace(tab_b)),
        ];
        ui.entries[0].binding = Some(backend("ses_indep_r3"));
        ui.entries[1].binding = Some(backend("ses_indep_r3"));
        ui.active = 0;
    }
    s.draft = TextEdit::new("independent draft from A");
    capture(&mut s);
    s.workspace.as_mut().unwrap().active = 1;
    s.draft = TextEdit::new("temporary draft in B");
    capture(&mut s);
    s.draft = TextEdit::new("");
    capture(&mut s);
    let snap = s.workspace.as_ref().unwrap().snapshot();
    let bytes = crate::workspace::encode(&snap).unwrap();
    let mut restarted = draft_state();
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::decode(&bytes).unwrap());
    ui.ready = true;
    restarted.workspace = Some(ui);
    restarted.show_launcher();
    assert!(recover_missing_session_draft(
        &mut restarted,
        "ses_indep_r3"
    ));
    let Tab::Workspace(after_a) = &restarted.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected tab A");
    };
    assert_eq!(
        after_a.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("independent draft from A")
    );

    // oversized (>32 KiB UTF-16) live edit AND removing the last attachment both
    // drop restored_drafts so a sibling Persisted clear cannot discard them.
    let mut over_s = draft_state();
    let mut tab_a = closed("ses_over", "restored baseline");
    tab_a.attachment_drafts.insert("ses_att_rm".into());
    tab_a.drafts.insert("ses_att_rm".into(), "keep text".into());
    let mut tab_b = closed("ses_over", "");
    tab_b.occurrence = 1;
    tab_b.active_session_id = None;
    tab_b.drafts.insert("ses_att_rm".into(), "".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(tab_a), Tab::Workspace(tab_b)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_over"));
    over_s.workspace = Some(ui);
    let huge = "x".repeat(crate::workspace::MAX_DRAFT + 10);
    over_s.draft = TextEdit::new(huge.clone());
    capture(&mut over_s);
    // Removing the last attachment while keeping text must also mark `ses_att_rm` as live-edited.
    over_s.draft = TextEdit::new(bound(&mut over_s, &backend("ses_att_rm")));
    over_s.composer.draft.attachments.clear();
    over_s.composer.attachments_missing = false;
    capture(&mut over_s);
    over_s.show_launcher();
    assert!(recover_missing_session_draft(&mut over_s, "ses_over"));
    assert!(recover_missing_session_draft(&mut over_s, "ses_att_rm"));
    assert!(adopt_recovered_draft(&mut over_s, "ses_check_over"));
    assert_eq!(bound(&mut over_s, &backend("ses_check_over")), huge);
    assert!(adopt_recovered_draft(&mut over_s, "ses_check_att"));
    assert_eq!(bound(&mut over_s, &backend("ses_check_att")), "keep text");

    // B clears a restored copy then CLOSES, AND A is still displaying the conversation
    // when deletion arrives; when A later leaves, A's untouched restored copy must NOT resurrect.
    let mut m1 = draft_state();
    let mut a_tab = closed("ses_m1", "stale copy");
    a_tab.active_session_id = Some("ses_m1".into());
    let mut b_tab = closed("ses_m1", "stale copy");
    b_tab.occurrence = 1;
    b_tab.active_session_id = Some("ses_m1".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a_tab), Tab::Workspace(b_tab)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_m1"));
    ui.entries[1].binding = Some(backend("ses_m1"));
    m1.workspace = Some(ui);
    m1.show_chat();
    m1.draft = TextEdit::new("stale copy");
    let mut tx = rune::Tx::default();
    // Switch to tab-1 so tab-0 stashes its live chat with its untouched restored copy.
    select(&mut m1, "tab-1", &mut tx);
    if let Some(l) = m1.screen.launcher_mut() {
        l.pending = false;
    }
    m1.draft = TextEdit::new("");
    capture(&mut m1);
    close(&mut m1, "tab-1", &mut tx);
    // Tab A is now active again (index 0) and still viewing `ses_m1` in chat.
    assert!(!m1.screen.is_launcher());
    assert!(!recover_missing_session_draft(&mut m1, "ses_m1"));
    assert!(unselect_session(&mut m1, "ses_m1"));
    let Tab::Workspace(after_m1) = &m1.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected tab A");
    };
    assert!(!after_m1.drafts.contains_key("ses_m1"));
    assert!(!after_m1.drafts.contains_key(NO_SESSION_DRAFT_ID));

    // queued SessionDeleted is drained on unselect_session (close_session) AND
    // direct new-session binding via bound_with_adopt captures, recovers, and adopts the outgoing
    // deleted session's draft into the newly created blank session.
    let mut m4 = draft_state();
    m4.draft = TextEdit::new(bound(&mut m4, &backend("ses_del_live")));
    m4.show_chat();
    m4.draft = TextEdit::new("typed right before new blank");
    let (ev_tx, ev_rx) = bounded(2);
    ev_tx
        .try_send(crate::transport::Event::SessionDeleted)
        .unwrap();
    m4.incoming = Some(ev_rx);
    let adopted_text = bound_with_adopt(&mut m4, &backend("ses_brand_new"), true);
    assert_eq!(adopted_text, "typed right before new blank");
    let Tab::Workspace(after_m4) = &m4.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace");
    };
    assert_eq!(
        after_m4.drafts.get("ses_brand_new").map(String::as_str),
        Some("typed right before new blank")
    );
    assert!(!after_m4.drafts.contains_key("ses_del_live"));

    // And unselect_session drains queued Event::SessionDeleted before dropping s.incoming.
    let mut m2 = draft_state();
    m2.draft = TextEdit::new(bound(&mut m2, &backend("ses_close_conv")));
    m2.show_chat();
    m2.draft = TextEdit::new("draft before close_session");
    let (ev_tx2, ev_rx2) = bounded(2);
    ev_tx2
        .try_send(crate::transport::Event::SessionDeleted)
        .unwrap();
    m2.incoming = Some(ev_rx2);
    assert!(unselect_session(&mut m2, "ses_close_conv"));
    let Tab::Workspace(after_m2) = &m2.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace");
    };
    assert_eq!(
        after_m2.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("draft before close_session")
    );

    // deferred pending_deleted proof retries via poll_pending_deleted even after
    // reopening a closed project carrying pending deletion proof.
    let mut m3 = draft_state();
    {
        let ui = m3.workspace.as_mut().unwrap();
        let closed_ws = closed("ses_retry_close", "survives close");
        let scope = crate::workspace::state::ProjectScope::from_workspace(&closed_ws);
        ui.closed = vec![closed_ws];
        ui.closed_pending_deleted = vec![(scope, "ses_retry_close".into())];
    }
    reopen(&mut m3);
    assert!(crate::workspace::state::drafts::poll_pending_deleted(
        &mut m3
    ));
    let Tab::Workspace(after_m3) = &m3.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace");
    };
    assert_eq!(
        after_m3.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("survives close")
    );
    assert!(!after_m3.drafts.contains_key("ses_retry_close"));
    assert!(
        m3.workspace
            .as_ref()
            .unwrap()
            .closed_pending_deleted
            .is_empty()
    );
}
