use super::*;

#[test]
fn closed_projections_preserve_distinct_copies_provenance_and_rebind_ordering() {
    use crate::workspace::NO_SESSION_DRAFT_ID;
    let mut tx = rune::Tx::default();

    // Same distinct A (independent text) + B (restored attachment-only)
    // closed scenario, but user reopens and binds the session first -> A is delivered while B
    // remains intact in ui.closed; a subsequent 404 recovers BOTH A and B into separate slots.
    let mut r9_b1 = draft_state();
    let mut a9_1 = closed("ses_r9_keep_b", "");
    a9_1.drafts.clear();
    a9_1.active_session_id = Some("ses_r9_keep_b".into());
    let mut b9_1 = closed("ses_r9_keep_b", "");
    b9_1.drafts.clear();
    b9_1.occurrence = 1;
    b9_1.active_session_id = None;
    b9_1.attachment_drafts.insert("ses_r9_keep_b".into());
    b9_1.attachment_parts.insert(
        "ses_r9_keep_b".into(),
        crate::composer::draft_storage::SavedParts::missing(),
    );
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a9_1), Tab::Workspace(b9_1)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r9_keep_b"));
    r9_b1.workspace = Some(ui);
    r9_b1.show_chat();
    r9_b1.draft = TextEdit::new("independent A on bind");
    capture(&mut r9_b1);
    close(&mut r9_b1, "tab-0", &mut tx);
    if let Some(l) = r9_b1.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut r9_b1, "tab-1", &mut tx);
    if let Some(l) = r9_b1.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r9_b1,
        &Project {
            id: "proj-r9b1".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    let delivered = bound(&mut r9_b1, &backend("ses_r9_keep_b"));
    assert_eq!(delivered, "independent A on bind");
    r9_b1.show_launcher();
    assert!(recover_missing_session_draft(&mut r9_b1, "ses_r9_keep_b"));
    let Tab::Workspace(after_r9_1) = &r9_b1.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected reopened tab");
    };
    let has_a = after_r9_1
        .drafts
        .values()
        .any(|v| v == "independent A on bind");
    let has_b = after_r9_1.attachment_drafts.iter().any(|k| {
        (k == NO_SESSION_DRAFT_ID || crate::workspace::is_recovered_draft_id(k))
            && !after_r9_1.drafts.contains_key(k)
    });
    assert!(has_a && has_b, "both A and B must survive 404 after bind");

    // Restore X in A, B, D. In A, edit X -> Y -> X (becomes independent while
    // retaining derived_from = X). Close A, close B, leave D open. Reopen in C & bind -> C gets A
    // WITH derived_from = X; clearing C yields Copy(X) so a 404 suppresses D's copy X.
    let mut r9_b2 = draft_state();
    let mut a9_2 = closed("ses_r9_deriv", "draft X");
    a9_2.active_session_id = Some("ses_r9_deriv".into());
    let mut b9_2 = closed("ses_r9_deriv", "draft X");
    b9_2.occurrence = 1;
    b9_2.active_session_id = None;
    let mut d9_2 = closed("ses_r9_deriv", "draft X");
    d9_2.occurrence = 2;
    d9_2.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![
            Tab::Workspace(a9_2),
            Tab::Workspace(b9_2),
            Tab::Workspace(d9_2),
        ],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r9_deriv"));
    r9_b2.workspace = Some(ui);
    r9_b2.show_chat();
    r9_b2.draft = TextEdit::new("draft Y");
    capture(&mut r9_b2);
    r9_b2.draft = TextEdit::new("draft X");
    capture(&mut r9_b2);
    close(&mut r9_b2, "tab-0", &mut tx);
    if let Some(l) = r9_b2.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut r9_b2, "tab-1", &mut tx);
    if let Some(l) = r9_b2.screen.launcher_mut() {
        l.pending = false;
    }
    new_tab(&mut r9_b2, &mut tx);
    if let Some(l) = r9_b2.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r9_b2,
        &Project {
            id: "proj-r9b2".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    let delivered = bound(&mut r9_b2, &backend("ses_r9_deriv"));
    assert_eq!(delivered, "draft X");
    r9_b2.show_chat();
    r9_b2.draft = TextEdit::new("");
    capture(&mut r9_b2);
    r9_b2.show_launcher();
    assert!(
        !recover_missing_session_draft(&mut r9_b2, "ses_r9_deriv"),
        "clearing C must carry derived_from = X and suppress D's untouched copy on 404"
    );

    // Restore X in two tabs with attachment_drafts marker and NO attachment_parts.
    // Edit X -> Y in Tab 0, close both tabs, reopen and hit 404 -> must recover ONLY Y and never
    // resurrect X despite None vs Some(SavedParts::missing()) representation difference.
    let mut r10_b = draft_state();
    let mut a10 = closed("ses_r10_norm", "draft X");
    a10.active_session_id = Some("ses_r10_norm".into());
    a10.attachment_drafts.insert("ses_r10_norm".into());
    let mut b10 = closed("ses_r10_norm", "draft X");
    b10.occurrence = 1;
    b10.active_session_id = None;
    b10.attachment_drafts.insert("ses_r10_norm".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a10), Tab::Workspace(b10)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r10_norm"));
    r10_b.workspace = Some(ui);
    r10_b.show_chat();
    r10_b.draft = TextEdit::new("draft Y");
    r10_b.composer.attachments_missing = true;
    capture(&mut r10_b);
    close(&mut r10_b, "tab-0", &mut tx);
    if let Some(l) = r10_b.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut r10_b, "tab-1", &mut tx);
    if let Some(l) = r10_b.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r10_b,
        &Project {
            id: "proj-r10b".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    assert!(recover_missing_session_draft(&mut r10_b, "ses_r10_norm"));
    let Tab::Workspace(after_r10) = &r10_b.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected reopened tab");
    };
    assert_eq!(
        after_r10
            .drafts
            .get(NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("draft Y")
    );
    assert!(
        !after_r10.drafts.values().any(|v| v == "draft X"),
        "normalized provenance must suppress superseded X instead of resurrecting it"
    );

    // Close two tabs with distinct drafts for the same session, then open C and D
    // before binding. Binding in C delivers the first draft while rearming D's pending_drafts so
    // binding in D delivers the second remaining closed draft.
    let mut r10_m1 = draft_state();
    let mut a10_1 = closed("ses_r10_order", "");
    a10_1.drafts.clear();
    a10_1.active_session_id = Some("ses_r10_order".into());
    let mut b10_1 = closed("ses_r10_order", "");
    b10_1.drafts.clear();
    b10_1.occurrence = 1;
    b10_1.active_session_id = Some("ses_r10_order".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a10_1), Tab::Workspace(b10_1)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r10_order"));
    ui.entries[1].binding = Some(backend("ses_r10_order"));
    r10_m1.workspace = Some(ui);
    r10_m1.show_chat();
    r10_m1.draft = TextEdit::new("distinct first");
    capture(&mut r10_m1);
    close(&mut r10_m1, "tab-0", &mut tx);
    if let Some(l) = r10_m1.screen.launcher_mut() {
        l.pending = false;
    }
    r10_m1.show_chat();
    r10_m1.draft = TextEdit::new("distinct second");
    capture(&mut r10_m1);
    close(&mut r10_m1, "tab-1", &mut tx);
    if let Some(l) = r10_m1.screen.launcher_mut() {
        l.pending = false;
    }
    // Open C (tab-2) and D (tab-3) before binding the session in either tab.
    opened(
        &mut r10_m1,
        &Project {
            id: "proj-r10-c".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    new_tab(&mut r10_m1, &mut tx);
    if let Some(l) = r10_m1.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r10_m1,
        &Project {
            id: "proj-r10-d".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    select(&mut r10_m1, "tab-2", &mut tx);
    if let Some(l) = r10_m1.screen.launcher_mut() {
        l.pending = false;
    }
    let first_delivered = bound(&mut r10_m1, &backend("ses_r10_order"));
    assert_eq!(first_delivered, "distinct second");
    // snapshot taken BEFORE D binds must already carry the remaining closed draft
    // on D so a restart before D binds never loses "distinct first".
    let snap_before_d = r10_m1.workspace.as_ref().unwrap().snapshot();
    assert_eq!(
        match &snap_before_d.tabs[1] {
            Tab::Workspace(w) => w.drafts.get("ses_r10_order").map(String::as_str),
            _ => None,
        },
        Some("distinct first"),
        "rearmed sibling D must hold the remaining closed draft in its snapshot before binding"
    );
    select(&mut r10_m1, "tab-3", &mut tx);
    if let Some(l) = r10_m1.screen.launcher_mut() {
        l.pending = false;
    }
    let second_delivered = bound(&mut r10_m1, &backend("ses_r10_order"));
    assert_eq!(second_delivered, "distinct first");

    // // (a) Close 3 tabs with 3 distinct drafts, open 3 tabs (C, D, E), bind C -> snapshot before
    // D or E binds must project ONE distinct remaining draft onto D and ONE onto E (all 3 survive).
    // (b) Open an extra 4th tab F for the same project before restarting -> F must NOT duplicate
    // any projected closed draft in the snapshot (1 projection per closed source).
    let mut r12 = draft_state();
    let mut t0 = closed("ses_r12_three", "");
    t0.drafts.clear();
    t0.active_session_id = Some("ses_r12_three".into());
    let mut t1 = closed("ses_r12_three", "");
    t1.drafts.clear();
    t1.occurrence = 1;
    t1.active_session_id = Some("ses_r12_three".into());
    let mut t2 = closed("ses_r12_three", "");
    t2.drafts.clear();
    t2.occurrence = 2;
    t2.active_session_id = Some("ses_r12_three".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(t0), Tab::Workspace(t1), Tab::Workspace(t2)],
        active: Some(0),
    });
    ui.ready = true;
    for i in 0..3 {
        ui.entries[i].binding = Some(backend("ses_r12_three"));
    }
    r12.workspace = Some(ui);
    for (key, text) in [
        ("tab-0", "draft one"),
        ("tab-1", "draft two"),
        ("tab-2", "draft three"),
    ] {
        r12.show_chat();
        r12.draft = TextEdit::new(text);
        capture(&mut r12);
        close(&mut r12, key, &mut tx);
        if let Some(l) = r12.screen.launcher_mut() {
            l.pending = false;
        }
    }
    // Open C (tab-3), D (tab-4), E (tab-5).
    for id in ["proj-r12-c", "proj-r12-d", "proj-r12-e"] {
        if id != "proj-r12-c" {
            new_tab(&mut r12, &mut tx);
            if let Some(l) = r12.screen.launcher_mut() {
                l.pending = false;
            }
        }
        opened(
            &mut r12,
            &Project {
                id: id.into(),
                path: "/fixture".into(),
                temporary: false,
            },
        );
    }
    // Bind C (tab-3): receives "draft three", while D and E project "draft two" and "draft one".
    select(&mut r12, "tab-3", &mut tx);
    if let Some(l) = r12.screen.launcher_mut() {
        l.pending = false;
    }
    r12.show_chat();
    r12.draft = TextEdit::new(bound(&mut r12, &backend("ses_r12_three")));
    assert_eq!(r12.draft.text, "draft three");
    capture(&mut r12);
    let snap_3 = r12.workspace.as_ref().unwrap().snapshot();
    let texts_3: Vec<&str> = snap_3
        .tabs
        .iter()
        .filter_map(|t| match t {
            Tab::Workspace(w) => w.drafts.get("ses_r12_three").map(String::as_str),
            _ => None,
        })
        .collect();
    assert_eq!(texts_3.len(), 3);
    assert!(texts_3.contains(&"draft three"));
    assert!(texts_3.contains(&"draft two"));
    assert!(texts_3.contains(&"draft one"));

    // Open a 4th tab F before restart: still only 3 snapshot entries (zero duplication!).
    new_tab(&mut r12, &mut tx);
    if let Some(l) = r12.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r12,
        &Project {
            id: "proj-r12-f".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    let snap_4 = r12.workspace.as_ref().unwrap().snapshot();
    let bytes_4 = crate::workspace::encode(&snap_4).unwrap();
    let mut hydrated_4 = Ui::new();
    hydrated_4.hydrate(crate::workspace::decode(&bytes_4).unwrap());
    let mut texts_4: Vec<&str> = hydrated_4
        .entries
        .iter()
        .filter_map(|e| match &e.saved {
            Tab::Workspace(w) => w.drafts.get("ses_r12_three").map(String::as_str),
            _ => None,
        })
        .collect();
    texts_4.sort_unstable();
    assert_eq!(
        texts_4,
        vec!["draft one", "draft three", "draft two"],
        "extra reopened tab must not duplicate or displace any of the 3 distinct drafts across restart"
    );

    // Closing two tabs with distinct restored drafts A then B and reopening
    // a single tab must project B (newest, matching direct delivery), not A.
    let mut r13_b1 = draft_state();
    let mut a13 = closed("ses_r13_order", "restored A");
    a13.active_session_id = None;
    let mut b13 = closed("ses_r13_order", "restored B");
    b13.occurrence = 1;
    b13.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a13), Tab::Workspace(b13)],
        active: Some(0),
    });
    ui.ready = true;
    r13_b1.workspace = Some(ui);
    close(&mut r13_b1, "tab-0", &mut tx);
    if let Some(l) = r13_b1.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut r13_b1, "tab-1", &mut tx);
    if let Some(l) = r13_b1.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r13_b1,
        &Project {
            id: "proj-r13-b1".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    let snap_b1 = r13_b1.workspace.as_ref().unwrap().snapshot();
    let bytes_b1 = crate::workspace::encode(&snap_b1).unwrap();
    let mut hydrated_b1 = Ui::new();
    hydrated_b1.hydrate(crate::workspace::decode(&bytes_b1).unwrap());
    let Tab::Workspace(reopened_b1) = &hydrated_b1.entries[0].saved else {
        panic!("expected workspace");
    };
    assert_eq!(
        reopened_b1.drafts.get("ses_r13_order").map(String::as_str),
        Some("restored B"),
        "single reopened tab must project newest restored draft B matching direct delivery"
    );

    // // (a) Closing tab E (which never had pending_drafts) with a new draft must immediately
    // project onto already-open pending tab D so restarting before D binds keeps E's draft.
    // (b) Clearing a restored copy on open sibling C via capture must immediately promote the
    // next eligible closed candidate onto pending tab D before restart.
    let mut r13_b2 = draft_state();
    let mut b2_res = closed("ses_r13_sync", "stale restored");
    b2_res.active_session_id = None;
    let mut c2_clr = closed("ses_r13_sync", "stale restored");
    c2_clr.occurrence = 1;
    c2_clr.active_session_id = Some("ses_r13_sync".into());
    let mut e2_ind = closed("ses_r13_sync", "");
    e2_ind.drafts.clear();
    e2_ind.occurrence = 2;
    e2_ind.active_session_id = Some("ses_r13_sync".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![
            Tab::Workspace(b2_res),
            Tab::Workspace(c2_clr),
            Tab::Workspace(e2_ind),
        ],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[1].binding = Some(backend("ses_r13_sync"));
    ui.entries[2].binding = Some(backend("ses_r13_sync"));
    r13_b2.workspace = Some(ui);
    r13_b2.show_chat();
    // Close B (restored), open D (projects B's restored copy initially), then close E with an
    // independent draft (E has no pending_drafts) -> D must project E's independent draft.
    close(&mut r13_b2, "tab-0", &mut tx);
    if let Some(l) = r13_b2.screen.launcher_mut() {
        l.pending = false;
    }
    new_tab(&mut r13_b2, &mut tx);
    if let Some(l) = r13_b2.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r13_b2,
        &Project {
            id: "proj-r13-d".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    // Switch to E (tab-2), author independent draft, and close E before D binds.
    select(&mut r13_b2, "tab-2", &mut tx);
    if let Some(l) = r13_b2.screen.launcher_mut() {
        l.pending = false;
    }
    r13_b2.show_chat();
    r13_b2.draft = TextEdit::new("from E without pending");
    capture(&mut r13_b2);
    close(&mut r13_b2, "tab-2", &mut tx);
    if let Some(l) = r13_b2.screen.launcher_mut() {
        l.pending = false;
    }
    // Verify D immediately projects E's draft right after E closes, before any other capture,
    // and that E is actually gone (only C and D remain).
    let snap_b2_immediate = r13_b2.workspace.as_ref().unwrap().snapshot();
    let bytes_b2_immediate = crate::workspace::encode(&snap_b2_immediate).unwrap();
    let mut hydrated_b2_immediate = Ui::new();
    hydrated_b2_immediate.hydrate(crate::workspace::decode(&bytes_b2_immediate).unwrap());
    assert_eq!(
        hydrated_b2_immediate.entries.len(),
        2,
        "E must be closed leaving only C and D"
    );
    let Tab::Workspace(rehydrated_d) = &hydrated_b2_immediate.entries[1].saved else {
        panic!("expected workspace D at index 1");
    };
    assert_eq!(
        rehydrated_d.drafts.get("ses_r13_sync").map(String::as_str),
        Some("from E without pending"),
        "closing E without pending_drafts must immediately project E's draft onto pending tab D"
    );
    // Switch to C (tab-1) and clear its restored copy -> D still keeps E's independent draft.
    select(&mut r13_b2, "tab-1", &mut tx);
    if let Some(l) = r13_b2.screen.launcher_mut() {
        l.pending = false;
    }
    r13_b2.show_chat();
    r13_b2.draft = TextEdit::new("");
    capture(&mut r13_b2);
    let snap_b2 = r13_b2.workspace.as_ref().unwrap().snapshot();
    let bytes_b2 = crate::workspace::encode(&snap_b2).unwrap();
    let mut hydrated_b2 = Ui::new();
    hydrated_b2.hydrate(crate::workspace::decode(&bytes_b2).unwrap());
    assert!(
        hydrated_b2.entries.iter().any(|e| matches!(
            &e.saved,
            Tab::Workspace(w) if w.drafts.get("ses_r13_sync").map(String::as_str) == Some("from E without pending")
        )),
        "closing E without pending_drafts must project E's draft onto pending tab D before restart"
    );

    // Pending tab D initially projects newest closed restored copy while an
    // older restored copy sits behind it; clearing the projected copy on open sibling C via
    // capture must immediately shift D's projection to the next candidate before restart.
    let mut r13_b2c = draft_state();
    let mut r_old = closed("ses_r13_clrshift", "restored old");
    r_old.active_session_id = None;
    let mut r_new = closed("ses_r13_clrshift", "restored new");
    r_new.occurrence = 1;
    r_new.active_session_id = None;
    let mut c_clr2 = closed("ses_r13_clrshift", "restored new");
    c_clr2.occurrence = 2;
    c_clr2.active_session_id = Some("ses_r13_clrshift".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![
            Tab::Workspace(r_old),
            Tab::Workspace(r_new),
            Tab::Workspace(c_clr2),
        ],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[2].binding = Some(backend("ses_r13_clrshift"));
    r13_b2c.workspace = Some(ui);
    close(&mut r13_b2c, "tab-0", &mut tx);
    if let Some(l) = r13_b2c.screen.launcher_mut() {
        l.pending = false;
    }
    close(&mut r13_b2c, "tab-1", &mut tx);
    if let Some(l) = r13_b2c.screen.launcher_mut() {
        l.pending = false;
    }
    new_tab(&mut r13_b2c, &mut tx);
    if let Some(l) = r13_b2c.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r13_b2c,
        &Project {
            id: "proj-r13-clrshift".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    // D initially projects "restored new"; now switch to C (tab-2) and clear "restored new".
    select(&mut r13_b2c, "tab-2", &mut tx);
    if let Some(l) = r13_b2c.screen.launcher_mut() {
        l.pending = false;
    }
    r13_b2c.show_chat();
    r13_b2c.draft = TextEdit::new("");
    capture(&mut r13_b2c);
    let snap_b2c = r13_b2c.workspace.as_ref().unwrap().snapshot();
    let bytes_b2c = crate::workspace::encode(&snap_b2c).unwrap();
    let mut hydrated_b2c = Ui::new();
    hydrated_b2c.hydrate(crate::workspace::decode(&bytes_b2c).unwrap());
    assert!(
        hydrated_b2c.entries.iter().any(|e| matches!(
            &e.saved,
            Tab::Workspace(w) if w.drafts.get("ses_r13_clrshift").map(String::as_str) == Some("restored old")
        )),
        "clearing projected restored copy on open sibling C must shift pending tab D to next closed candidate"
    );

    // Active-chat tab A has a pending deletion alongside closed drafts and
    // eligible sibling tab B. Closing A before the next poll must recover both closed drafts and
    // A's own draft onto surviving sibling B (not onto closing A in ui.closed), surviving restart.
    let mut r13_b3 = draft_state();
    let mut a3 = closed("ses_r13_close", "from closing A");
    a3.active_session_id = Some("ses_r13_close".into());
    let mut b3 = closed("ses_r13_close", "");
    b3.drafts.clear();
    b3.occurrence = 1;
    b3.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a3), Tab::Workspace(b3)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r13_close"));
    ui.entries[0].pending_deleted.insert("ses_r13_close".into());
    ui.closed = vec![closed("ses_r13_close", "from closed slot")];
    ui.closed_restored = vec![Default::default()];
    ui.closed_derived_from = vec![Default::default()];
    r13_b3.workspace = Some(ui);
    r13_b3.show_chat();
    r13_b3.draft = TextEdit::new("from closing A");
    close(&mut r13_b3, "tab-0", &mut tx);
    let snap_b3 = r13_b3.workspace.as_ref().unwrap().snapshot();
    let bytes_b3 = crate::workspace::encode(&snap_b3).unwrap();
    let mut hydrated_b3 = Ui::new();
    hydrated_b3.hydrate(crate::workspace::decode(&bytes_b3).unwrap());
    let Tab::Workspace(surviving_b) = &hydrated_b3.entries[0].saved else {
        panic!("expected surviving workspace B");
    };
    let mut recovered_b3: Vec<&str> = surviving_b
        .drafts
        .iter()
        .filter(|(k, _)| crate::workspace::is_local_draft_id(k))
        .map(|(_, v)| v.as_str())
        .collect();
    recovered_b3.sort_unstable();
    assert_eq!(
        recovered_b3,
        vec!["from closed slot", "from closing A"],
        "closing A with pending_deleted must land recovered drafts on surviving sibling B"
    );

    // Two tabs restore X; tab A edits X -> Y and closes so tab C projects Y
    // while tab B still holds untouched restored X. After restart, clearing Y and getting a 404
    // must NOT resurrect superseded ancestor X from tab B.
    let mut r13_m1 = draft_state();
    let mut ma = closed("ses_r13_anc", "ancestor X");
    ma.active_session_id = Some("ses_r13_anc".into());
    let mut mb = closed("ses_r13_anc", "ancestor X");
    mb.occurrence = 1;
    mb.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(ma), Tab::Workspace(mb)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r13_anc"));
    r13_m1.workspace = Some(ui);
    r13_m1.show_chat();
    r13_m1.draft = TextEdit::new("edited Y");
    capture(&mut r13_m1);
    close(&mut r13_m1, "tab-0", &mut tx);
    if let Some(l) = r13_m1.screen.launcher_mut() {
        l.pending = false;
    }
    new_tab(&mut r13_m1, &mut tx);
    if let Some(l) = r13_m1.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r13_m1,
        &Project {
            id: "proj-r13-m1".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    let snap_m1 = r13_m1.workspace.as_ref().unwrap().snapshot();
    let bytes_m1 = crate::workspace::encode(&snap_m1).unwrap();
    let mut restarted_m1 = draft_state();
    let mut ui_m1 = Ui::new();
    ui_m1.hydrate(crate::workspace::decode(&bytes_m1).unwrap());
    ui_m1.ready = true;
    // Verify rehydrated snapshot kept Y on C and pruned superseded ancestor X from B.
    let Tab::Workspace(rehydrated_b) = &ui_m1.entries[0].saved else {
        panic!("expected workspace B");
    };
    assert!(
        !rehydrated_b.drafts.contains_key("ses_r13_anc"),
        "snapshot must prune superseded ancestor X from B"
    );
    let Tab::Workspace(rehydrated_c) = &ui_m1.entries[1].saved else {
        panic!("expected workspace C");
    };
    assert_eq!(
        rehydrated_c.drafts.get("ses_r13_anc").map(String::as_str),
        Some("edited Y"),
        "snapshot must keep projected edit Y on C"
    );
    // Active tab is C (index 1, holding Y); bind, clear Y, and delete session -> X must not return.
    ui_m1.entries[1].binding = Some(backend("ses_r13_anc"));
    if let Tab::Workspace(w) = &mut ui_m1.entries[1].saved {
        w.active_session_id = Some("ses_r13_anc".into());
    }
    restarted_m1.workspace = Some(ui_m1);
    restarted_m1.show_chat();
    restarted_m1.draft = TextEdit::new("");
    capture(&mut restarted_m1);
    restarted_m1.show_launcher();
    assert!(
        !crate::workspace::recover_missing_session_draft(&mut restarted_m1, "ses_r13_anc"),
        "clearing projected edit Y after restart must not resurrect superseded ancestor X"
    );
}
