use super::*;

#[test]
fn clear_overflow_frees_space_for_deferred_closed_draft() {
    use crate::workspace::{
        MAX_DRAFT, MAX_STRINGS, decode, encode_for_save, snapshot_string_units,
    };

    let stale = closed("ses_old", "cleared sibling copy");
    let mut cleared = closed("ses_old", "");
    cleared.occurrence = 1;
    for id in ["one", "two", "pad"] {
        cleared.drafts.insert(id.into(), "x".repeat(MAX_DRAFT));
    }
    let mut archive = closed("ses_archive", "archived draft");
    archive.occurrence = 2;
    archive.view.archived_for_prompt_receipts = true;
    let mut saved = Ui::new().snapshot();
    saved.tabs = vec![
        Tab::Workspace(stale),
        Tab::Workspace(cleared),
        Tab::Workspace(archive.clone()),
    ];
    // The marker puts us one unit over budget. Removing both copies frees 34 units.
    let excess = snapshot_string_units(&saved).unwrap() - MAX_STRINGS;
    let Tab::Workspace(w) = &mut saved.tabs[1] else {
        unreachable!()
    };
    w.drafts
        .get_mut("pad")
        .unwrap()
        .truncate(MAX_DRAFT - excess + 1);
    let mut ui = Ui::new();
    ui.hydrate(saved);
    let deferred = closed("ses_gone", "unsent");
    ui.closed_pending_deleted
        .push((ProjectScope::from_workspace(&deferred), "ses_gone".into()));
    ui.fixture_push_closed(deferred, false);

    let (bytes, partial) = encode_for_save(&ui.snapshot()).unwrap();
    assert!(!partial);
    let mut restored = decode(&bytes).unwrap();
    assert_eq!(restored.tabs.pop(), Some(Tab::Workspace(archive)));
    let mut copies = 0;
    for tab in restored.tabs {
        if let Tab::Workspace(w) = tab {
            assert!(!w.drafts.contains_key("ses_old"));
            copies += w.drafts.values().filter(|text| *text == "unsent").count();
        }
    }
    assert_eq!(copies, 1);
}

#[test]
fn closed_clear_preserves_independent_draft_snapshot_legacy_marker_and_hook_proof() {
    use crate::workspace::NO_SESSION_DRAFT_ID;
    let mut tx = rune::Tx::default();

    // Tab A closes with its independent draft, then Tab B closes after clearing
    // a different copy for the same session. Both reopen and 404 recovery must keep Tab A's draft.
    for test_404 in [false, true] {
        let mut s = draft_state();
        let mut tab_a = closed("ses_close_indep", "");
        tab_a.drafts.clear();
        tab_a.active_session_id = Some("ses_close_indep".into());
        let mut tab_b = closed("ses_close_indep", "older copy in B");
        tab_b.occurrence = 1;
        tab_b.active_session_id = Some("ses_close_indep".into());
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
        ui.entries[0].binding = Some(backend("ses_close_indep"));
        ui.entries[1].binding = Some(backend("ses_close_indep"));
        s.workspace = Some(ui);
        s.show_chat();
        s.draft = TextEdit::new("independent draft from A");
        capture(&mut s);
        close(&mut s, "tab-0", &mut tx);
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
        }
        s.draft = TextEdit::new("");
        capture(&mut s);
        close(&mut s, "tab-1", &mut tx);
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = false;
        }
        reopen(&mut s);
        if test_404 {
            s.show_launcher();
            assert!(recover_missing_session_draft(&mut s, "ses_close_indep"));
            let Tab::Workspace(after) = &s.workspace.as_ref().unwrap().entries[0].saved else {
                panic!("expected reopened workspace");
            };
            assert_eq!(
                after.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
                Some("independent draft from A")
            );
        } else {
            assert_eq!(
                bound(&mut s, &backend("ses_close_indep")),
                "independent draft from A"
            );
        }
    }

    // B clears a restored copy then closes while A keeps its untouched restored
    // copy; saving a snapshot and restarting must NOT resurrect the cleared draft on 404.
    let mut snap_s = draft_state();
    let mut a_tab = closed("ses_closed_snap", "stale copy");
    a_tab.active_session_id = Some("ses_closed_snap".into());
    let mut b_tab = closed("ses_closed_snap", "stale copy");
    b_tab.occurrence = 1;
    b_tab.active_session_id = Some("ses_closed_snap".into());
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
    ui.entries[0].binding = Some(backend("ses_closed_snap"));
    ui.entries[1].binding = Some(backend("ses_closed_snap"));
    snap_s.workspace = Some(ui);
    snap_s.show_chat();
    snap_s.draft = TextEdit::new("stale copy");
    select(&mut snap_s, "tab-1", &mut tx);
    if let Some(l) = snap_s.screen.launcher_mut() {
        l.pending = false;
    }
    snap_s.draft = TextEdit::new("");
    capture(&mut snap_s);
    close(&mut snap_s, "tab-1", &mut tx);
    let bytes = crate::workspace::encode(&snap_s.workspace.as_ref().unwrap().snapshot()).unwrap();
    let mut restarted = draft_state();
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::decode(&bytes).unwrap());
    ui.ready = true;
    restarted.workspace = Some(ui);
    restarted.show_launcher();
    assert!(!recover_missing_session_draft(
        &mut restarted,
        "ses_closed_snap"
    ));

    // Opening a legacy v1 attachment-only marker without attachmentParts payload
    // materializes SavedParts::missing() without stripping restored provenance, so a sibling
    // targeted clear still suppresses that untouched restored copy.
    let mut legacy_s = draft_state();
    let mut a_leg = closed("ses_legacy_marker", "with marker");
    a_leg.attachment_drafts.insert("ses_legacy_marker".into());
    a_leg.active_session_id = None;
    let mut b_leg = closed("ses_legacy_marker", "with marker");
    b_leg.occurrence = 1;
    b_leg.attachment_drafts.insert("ses_legacy_marker".into());
    b_leg.active_session_id = Some("ses_legacy_marker".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a_leg), Tab::Workspace(b_leg)],
        active: Some(0),
    });
    ui.ready = true;
    legacy_s.workspace = Some(ui);
    // Open `ses_legacy_marker` in Tab A (which runs bound + capture and materializes SavedParts::missing()).
    legacy_s.draft = TextEdit::new(bound(&mut legacy_s, &backend("ses_legacy_marker")));
    legacy_s.show_chat();
    capture(&mut legacy_s);
    // Switch to Tab B and clear the restored copy completely.
    select(&mut legacy_s, "tab-1", &mut tx);
    if let Some(l) = legacy_s.screen.launcher_mut() {
        l.pending = false;
    }
    legacy_s.workspace.as_mut().unwrap().entries[1].binding = Some(backend("ses_legacy_marker"));
    legacy_s.draft = TextEdit::new("");
    legacy_s.composer.draft.attachments.clear();
    legacy_s.composer.attachments_missing = false;
    capture(&mut legacy_s);
    // Leave active chat in Tab A and trigger 404: untouched legacy marker copy must stay suppressed.
    select(&mut legacy_s, "tab-0", &mut tx);
    legacy_s.show_launcher();
    assert!(!recover_missing_session_draft(
        &mut legacy_s,
        "ses_legacy_marker"
    ));

    // session_deleted_hook delivers deletion proof independently of s.incoming
    // receiver lifetime (even after the conversation receiver is dropped or replaced).
    let mut hook_s = draft_state();
    hook_s.draft = TextEdit::new(bound(&mut hook_s, &backend("ses_hook_race")));
    hook_s.show_chat();
    hook_s.draft = TextEdit::new("draft during receiver replacement");
    capture(&mut hook_s);
    let hook = session_deleted_hook(&hook_s, "ses_hook_race").expect("hook created");
    // Drop receiver and switch to another session before late hook fires.
    hook_s.incoming = None;
    let _ = bound(&mut hook_s, &backend("ses_other_session"));
    hook();
    assert!(crate::workspace::state::drafts::drain_window_deleted_sessions(&mut hook_s));
    let Tab::Workspace(after_hook) = &hook_s.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace");
    };
    assert_eq!(
        after_hook
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("draft during receiver replacement")
    );
    assert!(!after_hook.drafts.contains_key("ses_hook_race"));

    // A closes with independent draft, B closes with restored copy, C (still open)
    // clears that restored copy and receives 404 before closing -> A's independent closed draft
    // must be recovered and B's cleared copy must NOT overwrite or purge it.
    let mut r5_b = draft_state();
    let mut a_ind = closed("ses_r5_bloq", "");
    a_ind.drafts.clear();
    a_ind.active_session_id = Some("ses_r5_bloq".into());
    let mut b_res = closed("ses_r5_bloq", "stale restored");
    b_res.occurrence = 1;
    b_res.active_session_id = None;
    let mut c_clr = closed("ses_r5_bloq", "stale restored");
    c_clr.occurrence = 2;
    c_clr.active_session_id = Some("ses_r5_bloq".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![
            Tab::Workspace(a_ind),
            Tab::Workspace(b_res),
            Tab::Workspace(c_clr),
        ],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r5_bloq"));
    ui.entries[2].binding = Some(backend("ses_r5_bloq"));
    r5_b.workspace = Some(ui);
    r5_b.show_chat();
    r5_b.draft = TextEdit::new("independent from closed A");
    capture(&mut r5_b);
    close(&mut r5_b, "tab-0", &mut tx);
    if let Some(l) = r5_b.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut r5_b, "tab-1", &mut tx);
    if let Some(l) = r5_b.screen.launcher_mut() {
        l.pending = false;
    }
    // Tab C is now active (index 0); clear its restored copy and receive 404 before closing.
    r5_b.draft = TextEdit::new("");
    capture(&mut r5_b);
    r5_b.show_launcher();
    assert!(recover_missing_session_draft(&mut r5_b, "ses_r5_bloq"));
    let Tab::Workspace(after_c) = &r5_b.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected tab C");
    };
    assert_eq!(
        after_c.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("independent from closed A")
    );

    // After manual unselect_session (previous == None), a late session_deleted_hook
    // proof queued in the same frame is drained BEFORE adopt_recovered_draft on bound_with_adopt.
    let mut r5_m2 = draft_state();
    r5_m2.draft = TextEdit::new(bound(&mut r5_m2, &backend("ses_manual_then_del")));
    r5_m2.show_chat();
    r5_m2.draft = TextEdit::new("draft after manual close");
    let late_hook = session_deleted_hook(&r5_m2, "ses_manual_then_del").expect("hook");
    assert!(unselect_session(&mut r5_m2, "ses_manual_then_del"));
    r5_m2.show_launcher();
    late_hook();
    let adopted = bound_with_adopt(&mut r5_m2, &backend("ses_fresh_blank"), true);
    assert_eq!(adopted, "draft after manual close");

    // Tab A is on the launcher with a restored copy (+ attachment marker);
    // Tab B clears that copy and closes; opening the session in Tab A must open EMPTY.
    let mut r5_m3 = draft_state();
    let mut a_wait = closed("ses_open_empty", "cleared elsewhere");
    a_wait.attachment_drafts.insert("ses_open_empty".into());
    a_wait.active_session_id = None;
    let mut b_clear = closed("ses_open_empty", "cleared elsewhere");
    b_clear.occurrence = 1;
    b_clear.attachment_drafts.insert("ses_open_empty".into());
    b_clear.active_session_id = Some("ses_open_empty".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a_wait), Tab::Workspace(b_clear)],
        active: Some(1),
    });
    ui.ready = true;
    ui.entries[1].binding = Some(backend("ses_open_empty"));
    r5_m3.workspace = Some(ui);
    r5_m3.draft = TextEdit::new("");
    r5_m3.composer.draft.attachments.clear();
    r5_m3.composer.attachments_missing = false;
    capture(&mut r5_m3);
    close(&mut r5_m3, "tab-1", &mut tx);
    if let Some(l) = r5_m3.screen.launcher_mut() {
        l.pending = false;
    }
    // Tab A is now active on launcher; opening `ses_open_empty` must NOT reload cleared text/attachments.
    let loaded = bound(&mut r5_m3, &backend("ses_open_empty"));
    assert_eq!(loaded, "");
    assert!(!r5_m3.composer.attachments_missing);

    // A closes with independent draft, B closes with restored copy, C (still open)
    // clears that restored copy, then 4th tab D opens & binds the session -> D must receive A's
    // independent draft (not B's cleared copy), and a subsequent 404 must recover A's draft.
    let mut r6_b = draft_state();
    let mut a6 = closed("ses_r6_bloq", "");
    a6.drafts.clear();
    a6.active_session_id = Some("ses_r6_bloq".into());
    let mut b6 = closed("ses_r6_bloq", "stale copy");
    b6.occurrence = 1;
    b6.active_session_id = None;
    let mut c6 = closed("ses_r6_bloq", "stale copy");
    c6.occurrence = 2;
    c6.active_session_id = Some("ses_r6_bloq".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a6), Tab::Workspace(b6), Tab::Workspace(c6)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r6_bloq"));
    ui.entries[2].binding = Some(backend("ses_r6_bloq"));
    r6_b.workspace = Some(ui);
    r6_b.show_chat();
    r6_b.draft = TextEdit::new("independent closed A");
    capture(&mut r6_b);
    close(&mut r6_b, "tab-0", &mut tx);
    if let Some(l) = r6_b.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut r6_b, "tab-1", &mut tx);
    if let Some(l) = r6_b.screen.launcher_mut() {
        l.pending = false;
    }
    // Tab C clears its restored copy without closing.
    r6_b.draft = TextEdit::new("");
    capture(&mut r6_b);
    // Open a 4th tab D for the same project and bind `ses_r6_bloq`.
    new_tab(&mut r6_b, &mut tx);
    if let Some(l) = r6_b.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r6_b,
        &Project {
            id: "proj-d".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    let delivered = bound(&mut r6_b, &backend("ses_r6_bloq"));
    assert_eq!(delivered, "independent closed A");
    r6_b.show_launcher();
    assert!(recover_missing_session_draft(&mut r6_b, "ses_r6_bloq"));
    let Tab::Workspace(after_d) = &r6_b.workspace.as_ref().unwrap().entries[1].saved else {
        panic!("expected tab D");
    };
    assert_eq!(
        after_d.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("independent closed A")
    );

    // Clearing tab already holds MAX_DRAFTS (24) recovered drafts -> snapshot
    // directly prunes the sibling's targeted restored copy so per-tab shedding cannot undo the clear.
    let mut r6_m1 = draft_state();
    let mut a_full = closed("ses_full_clr", "stale copy");
    a_full.active_session_id = None;
    let mut b_full = closed("ses_full_clr", "stale copy");
    b_full.occurrence = 1;
    b_full.active_session_id = Some("ses_full_clr".into());
    for i in 0..crate::workspace::MAX_DRAFTS {
        b_full.drafts.insert(
            format!(
                "{}{i:08x}-1234-4234-8234-123456789abc",
                crate::workspace::RECOVERED_DRAFT_PREFIX
            ),
            format!("rec-{i}"),
        );
    }
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a_full), Tab::Workspace(b_full)],
        active: Some(1),
    });
    ui.ready = true;
    ui.entries[1].binding = Some(backend("ses_full_clr"));
    r6_m1.workspace = Some(ui);
    r6_m1.draft = TextEdit::new("");
    capture(&mut r6_m1);
    let (bytes, _) =
        crate::workspace::encode_for_save(&r6_m1.workspace.as_ref().unwrap().snapshot()).unwrap();
    let mut restarted_full = draft_state();
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::decode(&bytes).unwrap());
    ui.ready = true;
    restarted_full.workspace = Some(ui);
    restarted_full.show_launcher();
    assert!(!recover_missing_session_draft(
        &mut restarted_full,
        "ses_full_clr"
    ));

    // Tab A closes with text-only, then Tab B closes with attachment-only for the
    // same session -> reopening / 404 recovery must deliver B's atomic attachment-only bundle
    // without stitching A's old text onto B's attachments.
    let mut r7_b = draft_state();
    let mut tab_a = closed("ses_r7_atomic", "old text from A");
    tab_a.active_session_id = Some("ses_r7_atomic".into());
    let mut tab_b = closed("ses_r7_atomic", "");
    tab_b.drafts.clear();
    tab_b.occurrence = 1;
    tab_b.active_session_id = Some("ses_r7_atomic".into());
    tab_b.attachment_drafts.insert("ses_r7_atomic".into());
    tab_b.attachment_parts.insert(
        "ses_r7_atomic".into(),
        crate::composer::draft_storage::SavedParts::missing(),
    );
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
    ui.entries[0].binding = Some(backend("ses_r7_atomic"));
    ui.entries[1].binding = Some(backend("ses_r7_atomic"));
    r7_b.workspace = Some(ui);
    r7_b.show_chat();
    r7_b.draft = TextEdit::new("old text from A");
    capture(&mut r7_b);
    close(&mut r7_b, "tab-0", &mut tx);
    if let Some(l) = r7_b.screen.launcher_mut() {
        l.pending = false;
    }
    r7_b.draft = TextEdit::new("");
    r7_b.composer.attachments_missing = true;
    capture(&mut r7_b);
    close(&mut r7_b, "tab-1", &mut tx);
    if let Some(l) = r7_b.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r7_b,
        &Project {
            id: "proj-r7b".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    let delivered = bound(&mut r7_b, &backend("ses_r7_atomic"));
    assert_eq!(
        delivered, "",
        "must not stitch A's text onto B's attachments"
    );
    assert!(r7_b.composer.attachments_missing);

    // Tab B closes with restored copy, Tab C clears it open, Tab D reopens
    // (filtering out B's copy), THEN Tab E closes with an independent draft before D binds ->
    // binding in D still revalidates `ui.closed` and delivers E's independent draft.
    let mut r7_m1 = draft_state();
    let mut b7 = closed("ses_r7_pend", "stale restored");
    b7.active_session_id = None;
    let mut c7 = closed("ses_r7_pend", "stale restored");
    c7.occurrence = 1;
    c7.active_session_id = Some("ses_r7_pend".into());
    let mut e7 = closed("ses_r7_pend", "");
    e7.drafts.clear();
    e7.occurrence = 2;
    e7.active_session_id = Some("ses_r7_pend".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(b7), Tab::Workspace(c7), Tab::Workspace(e7)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[1].binding = Some(backend("ses_r7_pend"));
    ui.entries[2].binding = Some(backend("ses_r7_pend"));
    r7_m1.workspace = Some(ui);
    r7_m1.show_chat();
    close(&mut r7_m1, "tab-0", &mut tx);
    if let Some(l) = r7_m1.screen.launcher_mut() {
        l.pending = false;
    }
    // Tab C (now index 0) clears its restored copy without closing.
    r7_m1.draft = TextEdit::new("");
    capture(&mut r7_m1);
    // Open Tab D for the same project (B's closed copy is filtered out by C's clear).
    new_tab(&mut r7_m1, &mut tx);
    if let Some(l) = r7_m1.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r7_m1,
        &Project {
            id: "proj-r7m1".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    // Switch to Tab E (index 1), author an independent draft, and close Tab E before D binds.
    select(&mut r7_m1, "tab-2", &mut tx);
    if let Some(l) = r7_m1.screen.launcher_mut() {
        l.pending = false;
    }
    r7_m1.show_chat();
    r7_m1.draft = TextEdit::new("independent from E");
    capture(&mut r7_m1);
    close(&mut r7_m1, "tab-2", &mut tx);
    if let Some(l) = r7_m1.screen.launcher_mut() {
        l.pending = false;
    }
    // Now switch to Tab D (the opened tab) and bind `ses_r7_pend`: must receive E's draft.
    select(&mut r7_m1, "tab-3", &mut tx);
    assert_eq!(r7_m1.workspace.as_ref().unwrap().entries.len(), 2);
    assert_eq!(r7_m1.workspace.as_ref().unwrap().active_key(), "tab-3");
    let delivered = bound(&mut r7_m1, &backend("ses_r7_pend"));
    assert_eq!(delivered, "independent from E");

    // Snapshot already at MAX_STRINGS with stale sibling copy in Tab A and a clear
    // in Tab B (< MAX_DRAFTS) -> Ui::snapshot() prunes Tab A directly instead of emitting a
    // sheddable "" tombstone, so encode_for_save + restart + 404 cannot resurrect Tab A's copy.
    let mut r7_m2 = draft_state();
    let mut a_str = closed("ses_r7_str", "stale copy");
    a_str.active_session_id = Some("ses_r7_str".into());
    let mut b_str = closed("ses_r7_str", "stale copy");
    b_str.occurrence = 1;
    b_str.active_session_id = Some("ses_r7_str".into());
    b_str
        .drafts
        .insert(NO_SESSION_DRAFT_ID.into(), "b".repeat(144));
    let mut tabs_str = vec![Tab::Workspace(a_str), Tab::Workspace(b_str)];
    for i in 0..24 {
        let mut filler = closed("ses_fill", "");
        filler.drafts.clear();
        filler.active_session_id = None;
        filler.occurrence = (i + 2) as u64;
        filler.folder = format!("/s{i:02}/{}", "m".repeat(4_060));
        tabs_str.push(Tab::Workspace(filler));
    }
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: tabs_str,
        active: Some(1),
    });
    ui.ready = true;
    ui.entries[1].binding = Some(backend("ses_r7_str"));
    r7_m2.workspace = Some(ui);
    r7_m2.draft = TextEdit::new("");
    capture(&mut r7_m2);
    let snap_m2 = r7_m2.workspace.as_ref().unwrap().snapshot();
    assert!(
        matches!(&snap_m2.tabs[0], Tab::Workspace(w) if !w.drafts.contains_key("ses_r7_str")),
        "tombstone overflow must directly prune Tab A's stale copy"
    );
    let (bytes_m2, _) = crate::workspace::encode_for_save(&snap_m2).unwrap();
    let mut restarted_m2 = draft_state();
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::decode(&bytes_m2).unwrap());
    ui.ready = true;
    restarted_m2.workspace = Some(ui);
    restarted_m2.show_launcher();
    assert!(!recover_missing_session_draft(
        &mut restarted_m2,
        "ses_r7_str"
    ));

    // Tab A closes with independent text, then Tab B closes with an untouched
    // restored attachment-only copy for the same session -> reopen AND 404 recovery must prefer
    // A's independent draft rather than clobbering it with B's restored copy.
    let mut r8_b = draft_state();
    let mut tab_a8 = closed("ses_r8_indep", "");
    tab_a8.drafts.clear();
    tab_a8.active_session_id = Some("ses_r8_indep".into());
    let mut tab_b8 = closed("ses_r8_indep", "");
    tab_b8.drafts.clear();
    tab_b8.occurrence = 1;
    tab_b8.active_session_id = None;
    tab_b8.attachment_drafts.insert("ses_r8_indep".into());
    tab_b8.attachment_parts.insert(
        "ses_r8_indep".into(),
        crate::composer::draft_storage::SavedParts::missing(),
    );
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(tab_a8), Tab::Workspace(tab_b8)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r8_indep"));
    r8_b.workspace = Some(ui);
    r8_b.show_chat();
    r8_b.draft = TextEdit::new("independent text from A");
    capture(&mut r8_b);
    close(&mut r8_b, "tab-0", &mut tx);
    if let Some(l) = r8_b.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut r8_b, "tab-1", &mut tx);
    if let Some(l) = r8_b.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r8_b,
        &Project {
            id: "proj-r8b".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    assert!(recover_missing_session_draft(&mut r8_b, "ses_r8_indep"));
    let Tab::Workspace(after_r8) = &r8_b.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected reopened tab");
    };
    assert_eq!(
        after_r8.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("independent text from A")
    );
    assert!(!after_r8.attachment_drafts.contains(NO_SESSION_DRAFT_ID));
    assert!(
        after_r8
            .attachment_drafts
            .iter()
            .any(|k| crate::workspace::is_recovered_draft_id(k)),
        "B's distinct restored attachment-only draft must also be recovered separately"
    );

    // A valid v1 snapshot where Tab B has drafts[id] = "" alongside an attachment
    // marker and Tab A has text for the same session must NOT treat Tab B as a clear tombstone or
    // prune Tab A's text even when snapshot budgets are exceeded.
    let mut r8_m1 = draft_state();
    let mut a8_m1 = closed("ses_r8_att_empty", "text from A");
    a8_m1.active_session_id = Some("ses_r8_att_empty".into());
    let mut b8_m1 = closed("ses_r8_att_empty", "");
    b8_m1.occurrence = 1;
    b8_m1.active_session_id = Some("ses_r8_att_empty".into());
    b8_m1.attachment_drafts.insert("ses_r8_att_empty".into());
    b8_m1
        .drafts
        .insert(NO_SESSION_DRAFT_ID.into(), "b".repeat(160));
    let mut tabs_r8 = vec![Tab::Workspace(a8_m1), Tab::Workspace(b8_m1)];
    for i in 0..24 {
        let mut filler = closed("ses_fill", "");
        filler.drafts.clear();
        filler.active_session_id = None;
        filler.occurrence = (i + 2) as u64;
        filler.folder = format!("/r{i:02}/{}", "m".repeat(4_060));
        tabs_r8.push(Tab::Workspace(filler));
    }
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: tabs_r8,
        active: Some(1),
    });
    ui.ready = true;
    r8_m1.workspace = Some(ui);
    let snap_r8 = r8_m1.workspace.as_ref().unwrap().snapshot();
    assert_eq!(
        match &snap_r8.tabs[0] {
            Tab::Workspace(w) => w.drafts.get("ses_r8_att_empty").map(String::as_str),
            _ => None,
        },
        Some("text from A")
    );
}
