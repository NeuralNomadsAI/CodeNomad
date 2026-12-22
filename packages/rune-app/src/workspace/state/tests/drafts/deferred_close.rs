use super::*;

#[test]
fn deferred_close_preserves_closed_drafts_on_uuid_failure_and_multi_tab_packing() {
    let mut tx = rune::Tx::default();

    // Tab A (index 0, launcher) is closing while Tab B (index 1) stays open;
    // a queued window deletion notification in `ui.deleted_sessions` must recover both closed
    // drafts and A's own draft onto surviving Tab B rather than onto closing Tab A.
    let mut r14_b = draft_state();
    let mut a14 = closed("ses_r14_q", "from closing A");
    a14.active_session_id = None;
    let mut b14 = closed("ses_r14_q", "");
    b14.drafts.clear();
    b14.occurrence = 1;
    b14.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a14.clone()), Tab::Workspace(b14)],
        active: Some(0),
    });
    ui.ready = true;
    ui.closed = vec![closed("ses_r14_q", "from closed q")];
    ui.closed_restored = vec![Default::default()];
    ui.closed_derived_from = vec![Default::default()];
    let scope_r14 = crate::workspace::state::ProjectScope::from_workspace(&a14);
    let _ = ui.deleted_sessions.0.try_send((
        scope_r14,
        "ses_r14_q".into(),
        (&backend("ses_r14_q")).into(),
    ));
    r14_b.workspace = Some(ui);
    r14_b.show_launcher();
    close(&mut r14_b, "tab-0", &mut tx);
    let snap_r14_b = r14_b.workspace.as_ref().unwrap().snapshot();
    let bytes_r14_b = crate::workspace::encode(&snap_r14_b).unwrap();
    let mut hydrated_r14_b = Ui::new();
    hydrated_r14_b.hydrate(crate::workspace::decode(&bytes_r14_b).unwrap());
    let Tab::Workspace(surviving_r14_b) = &hydrated_r14_b.entries[0].saved else {
        panic!("expected surviving workspace B");
    };
    let mut texts_r14_b: Vec<&str> = surviving_r14_b
        .drafts
        .iter()
        .filter(|(k, _)| crate::workspace::is_local_draft_id(k))
        .map(|(_, v)| v.as_str())
        .collect();
    texts_r14_b.sort_unstable();
    assert_eq!(
        texts_r14_b,
        vec!["from closed q", "from closing A"],
        "queued window deletion during tab close must route drafts onto surviving sibling B"
    );

    // Two closed drafts require a UUID slot; if UUID reservation fails during
    // closing Tab A while Tab B has no projection for the session, close must be deferred so
    // neither the closed drafts nor retry state are stranded and lost across restart.
    let mut r14_m1 = draft_state();
    let mut a14m = closed("ses_r14_def", "from A deferred");
    a14m.active_session_id = Some("ses_r14_def".into());
    let mut b14m = closed("ses_r14_def", "");
    b14m.drafts.clear();
    b14m.occurrence = 1;
    b14m.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a14m), Tab::Workspace(b14m)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r14_def"));
    ui.entries[0].pending_deleted.insert("ses_r14_def".into());
    ui.closed = vec![
        closed("ses_r14_def", "closed def 1"),
        closed("ses_r14_def", "closed def 2"),
    ];
    ui.closed_restored = vec![Default::default(), Default::default()];
    ui.closed_derived_from = vec![Default::default(), Default::default()];
    r14_m1.workspace = Some(ui);
    r14_m1.show_chat();
    r14_m1.draft = TextEdit::new("from A deferred");
    crate::workspace::state::tabs::close_with_uuid(&mut r14_m1, "tab-0", &mut tx, || None);
    assert_eq!(
        r14_m1.workspace.as_ref().unwrap().entries.len(),
        2,
        "close must be deferred while deletion recovery cannot reserve UUID slots"
    );
    assert!(
        r14_m1.workspace.as_ref().unwrap().entries[0]
            .pending_deleted
            .contains("ses_r14_def"),
        "deferred close must keep pending_deleted armed on A"
    );
    // immediately after failed reservation (before the second close click),
    // encode -> decode -> hydrate must still persist all 3 drafts across available v1 slots.
    let snap_def = r14_m1.workspace.as_ref().unwrap().snapshot();
    let bytes_def = crate::workspace::encode(&snap_def).unwrap();
    let mut hydrated_def = Ui::new();
    hydrated_def.hydrate(crate::workspace::decode(&bytes_def).unwrap());
    let mut persisted_def: Vec<&str> = hydrated_def
        .entries
        .iter()
        .filter_map(|e| match &e.saved {
            Tab::Workspace(w) => Some(w.drafts.values().map(String::as_str).collect::<Vec<_>>()),
            _ => None,
        })
        .flatten()
        .collect();
    persisted_def.sort_unstable();
    assert_eq!(
        persisted_def,
        vec!["closed def 1", "closed def 2", "from A deferred"],
        "snapshot immediately after failed reservation must preserve all 3 drafts across v1 slots"
    );
    // Once UUID allocation works again, closing A succeeds and lands all 3 drafts on B.
    close(&mut r14_m1, "tab-0", &mut tx);
    assert_eq!(r14_m1.workspace.as_ref().unwrap().entries.len(), 1);
    let Tab::Workspace(surviving_m1) = &r14_m1.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected surviving workspace B");
    };
    let mut texts_m1: Vec<&str> = surviving_m1
        .drafts
        .iter()
        .filter(|(k, _)| crate::workspace::is_local_draft_id(k))
        .map(|(_, v)| v.as_str())
        .collect();
    texts_m1.sort_unstable();
    assert_eq!(
        texts_m1,
        vec!["closed def 1", "closed def 2", "from A deferred"],
        "retry close after UUID recovery must deliver every draft onto surviving sibling B"
    );

    // Legacy closed order [A, "", B] masks A and delivers B on first bind;
    // consuming the tombstone must also prune masked A so a second bind never resurrects A.
    let mut r14_m2 = draft_state();
    let mut ui = Ui::new();
    ui.fixture_ready();
    ui.closed = vec![
        closed("ses_r14_tomb", "masked A"),
        closed("ses_r14_tomb", ""),
        closed("ses_r14_tomb", "live B"),
    ];
    ui.closed_restored = vec![Default::default(), Default::default(), Default::default()];
    ui.closed_derived_from = vec![Default::default(), Default::default(), Default::default()];
    r14_m2.workspace = Some(ui);
    opened(
        &mut r14_m2,
        &Project {
            id: "proj-r14-c".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    new_tab(&mut r14_m2, &mut tx);
    if let Some(l) = r14_m2.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r14_m2,
        &Project {
            id: "proj-r14-d".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    select(&mut r14_m2, "tab-0", &mut tx);
    if let Some(l) = r14_m2.screen.launcher_mut() {
        l.pending = false;
    }
    assert_eq!(bound(&mut r14_m2, &backend("ses_r14_tomb")), "live B");
    select(&mut r14_m2, "tab-1", &mut tx);
    if let Some(l) = r14_m2.screen.launcher_mut() {
        l.pending = false;
    }
    assert_eq!(
        bound(&mut r14_m2, &backend("ses_r14_tomb")),
        "",
        "second bind must not resurrect A masked by consumed tombstone"
    );

    // Active tab A displays a deleted session and inactive sibling B has its
    // own draft for that session (2 open slots needed -> requires 1 UUID). If UUID reservation
    // fails, neither A nor B is mutated: A keeps its active_session_id, binding, and editable
    // draft via capture().
    let mut r15_b2 = draft_state();
    let mut a15 = closed("ses_r15_atom", "from A");
    a15.active_session_id = Some("ses_r15_atom".into());
    let mut b15 = closed("ses_r15_atom", "from B");
    b15.occurrence = 1;
    b15.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a15), Tab::Workspace(b15)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].binding = Some(backend("ses_r15_atom"));
    ui.entries[0].pending_deleted.insert("ses_r15_atom".into());
    r15_b2.workspace = Some(ui);
    r15_b2.show_chat();
    r15_b2.draft = TextEdit::new("from A");
    crate::workspace::state::tabs::close_with_uuid(&mut r15_b2, "tab-0", &mut tx, || None);
    let ui_after_b2 = r15_b2.workspace.as_ref().unwrap();
    assert_eq!(ui_after_b2.entries.len(), 2);
    let Tab::Workspace(a15_after) = &ui_after_b2.entries[0].saved else {
        panic!("expected workspace A");
    };
    assert_eq!(a15_after.active_session_id.as_deref(), Some("ses_r15_atom"));
    assert_eq!(
        a15_after.drafts.get("ses_r15_atom").map(String::as_str),
        Some("from A")
    );
    let Tab::Workspace(b15_after) = &ui_after_b2.entries[1].saved else {
        panic!("expected workspace B");
    };
    assert_eq!(
        b15_after.drafts.get("ses_r15_atom").map(String::as_str),
        Some("from B"),
        "failed reservation must also leave sibling B untouched"
    );
    assert_eq!(
        ui_after_b2.entries[0]
            .binding
            .as_ref()
            .map(|b| b.session.as_str()),
        Some("ses_r15_atom")
    );
    // while A stays open in active chat after a deferred close, background
    // poll_pending_deleted must NOT detach A's active_session_id / binding.
    let _ = crate::workspace::state::drafts::poll_pending_deleted(&mut r15_b2);
    let ui_after_poll = r15_b2.workspace.as_ref().unwrap();
    let Tab::Workspace(a15_polled) = &ui_after_poll.entries[0].saved else {
        panic!("expected workspace A");
    };
    assert_eq!(
        a15_polled.active_session_id.as_deref(),
        Some("ses_r15_atom"),
        "background poll must not detach active_session_id on open active-chat tab"
    );
    assert_eq!(
        ui_after_poll.entries[0]
            .binding
            .as_ref()
            .map(|b| b.session.as_str()),
        Some("ses_r15_atom"),
        "background poll must not clear binding.session on open active-chat tab"
    );
    // Subsequent edits on A must still be captured while A stays open.
    r15_b2.draft = TextEdit::new("from A edited");
    capture(&mut r15_b2);
    let Tab::Workspace(a15_edited) = &r15_b2.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected workspace A");
    };
    assert_eq!(
        a15_edited.drafts.get("ses_r15_atom").map(String::as_str),
        Some("from A edited")
    );

    // Tab A (index 0, launcher) defers close due
    // to UUID failure alongside 2 closed drafts and sibling B (no projection).
    // (a) Deferring close advances ui.revision so persistence saves the fallback projection.
    // (b) When UUIDs recover and poll_pending_deleted runs BEFORE the second close click, drafts
    // route onto surviving B (not A), and after the second close click only B (occurrence 1) remains.
    let mut r15_b3 = draft_state();
    let mut a15_3 = closed("ses_r15_poll", "");
    a15_3.drafts.clear();
    a15_3.active_session_id = None;
    let mut b15_3 = closed("ses_r15_poll", "");
    b15_3.drafts.clear();
    b15_3.occurrence = 1;
    b15_3.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(a15_3.clone()), Tab::Workspace(b15_3)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].pending_deleted.insert("ses_r15_poll".into());
    ui.closed = vec![
        closed("ses_r15_poll", "poll closed 1"),
        closed("ses_r15_poll", "poll closed 2"),
    ];
    ui.closed_restored = vec![Default::default(), Default::default()];
    ui.closed_derived_from = vec![Default::default(), Default::default()];
    // pre-arm closed_pending_deleted and attach a real Store so we specifically
    // prove that transitioning closing_deferred -> true advances revision and stages the snapshot
    // on its own.
    #[cfg(not(target_arch = "wasm32"))]
    let store_parent = {
        let parent = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        std::fs::create_dir(&parent).unwrap();
        let store =
            crate::platform::block_on(crate::platform::storage::Store::open(parent.join("rune")))
                .unwrap();
        ui.persistence.store = Some(store);
        parent
    };
    ui.closed_pending_deleted.push((
        crate::workspace::state::ProjectScope::from_workspace(&a15_3),
        "ses_r15_poll".into(),
    ));
    let rev_before_defer = ui.revision;
    r15_b3.workspace = Some(ui);
    r15_b3.show_launcher();
    crate::workspace::state::tabs::close_with_uuid(&mut r15_b3, "tab-0", &mut tx, || None);
    let ui_after_defer = r15_b3.workspace.as_ref().unwrap();
    assert_eq!(ui_after_defer.entries.len(), 2);
    assert!(
        ui_after_defer.revision > rev_before_defer,
        "setting closing_deferred must advance revision even when closed_pending_deleted was already armed"
    );
    #[cfg(not(target_arch = "wasm32"))]
    assert_eq!(
        ui_after_defer.staged_revision,
        Some(ui_after_defer.revision),
        "setting closing_deferred must stage the updated snapshot revision"
    );
    // Poll runs before second close click: must deposit drafts onto B, not deferred-closing A.
    assert!(crate::workspace::state::drafts::poll_pending_deleted(
        &mut r15_b3
    ));
    close(&mut r15_b3, "tab-0", &mut tx);
    let snap_b3 = r15_b3.workspace.as_ref().unwrap().snapshot();
    let bytes_b3 = crate::workspace::encode(&snap_b3).unwrap();
    let mut hydrated_b3 = Ui::new();
    hydrated_b3.hydrate(crate::workspace::decode(&bytes_b3).unwrap());
    assert_eq!(
        hydrated_b3.entries.len(),
        1,
        "A must be closed leaving only surviving sibling B"
    );
    let Tab::Workspace(surviving_b3) = &hydrated_b3.entries[0].saved else {
        panic!("expected surviving workspace B");
    };
    assert_eq!(
        surviving_b3.occurrence, 1,
        "surviving tab must be B (occurrence 1), not closed tab A"
    );
    let mut texts_b3: Vec<&str> = surviving_b3
        .drafts
        .iter()
        .filter(|(k, _)| crate::workspace::is_local_draft_id(k))
        .map(|(_, v)| v.as_str())
        .collect();
    texts_b3.sort_unstable();
    assert_eq!(
        texts_b3,
        vec!["poll closed 1", "poll closed 2"],
        "poll after deferred close must route recovered drafts onto surviving sibling B"
    );
    drop(r15_b3);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = std::fs::remove_dir_all(&store_parent);

    // A queued deletion failure on an unrelated project must not block closing
    // a tab of another project.
    let mut r15_m3 = draft_state();
    let mut p_other = closed("ses_other_proj", "other open");
    p_other.folder = "/other-project".into();
    p_other.active_session_id = None;
    let mut p_close = closed("ses_clean_proj", "clean draft");
    p_close.folder = "/clean-project".into();
    p_close.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(p_other.clone()), Tab::Workspace(p_close)],
        active: Some(1),
    });
    ui.ready = true;
    let mut other_c1 = closed("ses_other_proj", "other closed 1");
    other_c1.folder = "/other-project".into();
    let mut other_c2 = closed("ses_other_proj", "other closed 2");
    other_c2.folder = "/other-project".into();
    ui.closed = vec![other_c1, other_c2];
    ui.closed_restored = vec![Default::default(), Default::default()];
    ui.closed_derived_from = vec![Default::default(), Default::default()];
    let _ = ui.deleted_sessions.0.try_send((
        crate::workspace::state::ProjectScope::from_workspace(&p_other),
        "ses_other_proj".into(),
        (&backend("ses_other_proj")).into(),
    ));
    r15_m3.workspace = Some(ui);
    r15_m3.show_launcher();
    crate::workspace::state::tabs::close_with_uuid(&mut r15_m3, "tab-1", &mut tx, || None);
    assert_eq!(
        r15_m3.workspace.as_ref().unwrap().entries.len(),
        1,
        "deferred deletion on unrelated project must not block closing tab-1"
    );

    // // (a) Fallback snapshot projection must skip a full 24-draft tab AND a tab whose
    // __no_session_draft__ is marked cleared, landing __no_session_draft__ on a 3rd tab with room.
    // (b) Joint packing: A and B each have 23 drafts, only B already owns key S; with 2 closed
    // drafts for S, __no_session_draft__ must go to B (24/24) and S to A (24/24) without overflow.
    // (c) When every tab is already at 24/24, fallback must never force an over-quota insertion.
    let mut r16_b3 = draft_state();
    let mut full_tab = closed("ses_r16_cap", "");
    full_tab.drafts.clear();
    full_tab.active_session_id = None;
    for i in 0..crate::workspace::MAX_DRAFTS {
        full_tab
            .drafts
            .insert(format!("ses_fill_{i:02}"), format!("fill {i}"));
    }
    let mut cleared_tab = closed("ses_r16_cap", "");
    cleared_tab.drafts.clear();
    cleared_tab.occurrence = 1;
    cleared_tab.active_session_id = None;
    let mut room_tab = closed("ses_r16_cap", "");
    room_tab.drafts.clear();
    room_tab.occurrence = 2;
    room_tab.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![
            Tab::Workspace(full_tab.clone()),
            Tab::Workspace(cleared_tab),
            Tab::Workspace(room_tab),
        ],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[1]
        .cleared
        .insert(crate::workspace::NO_SESSION_DRAFT_ID.into());
    ui.closed = vec![
        closed("ses_r16_cap", "fallback 1"),
        closed("ses_r16_cap", "fallback 2"),
    ];
    ui.closed_restored = vec![Default::default(), Default::default()];
    ui.closed_derived_from = vec![Default::default(), Default::default()];
    ui.closed_pending_deleted.push((
        crate::workspace::state::ProjectScope::from_workspace(&full_tab),
        "ses_r16_cap".into(),
    ));
    r16_b3.workspace = Some(ui);
    let snap_r16_b3 = r16_b3.workspace.as_ref().unwrap().snapshot();
    let bytes_r16_b3 = crate::workspace::encode(&snap_r16_b3).unwrap();
    let decoded_r16_b3 = crate::workspace::decode(&bytes_r16_b3).unwrap();
    let Tab::Workspace(dec_full) = &decoded_r16_b3.tabs[0] else {
        panic!("expected full tab");
    };
    let Tab::Workspace(dec_cleared) = &decoded_r16_b3.tabs[1] else {
        panic!("expected cleared tab");
    };
    let Tab::Workspace(dec_room) = &decoded_r16_b3.tabs[2] else {
        panic!("expected room tab");
    };
    assert_eq!(
        dec_full.drafts.len(),
        crate::workspace::MAX_DRAFTS,
        "full 24-draft tab must not lose any draft to fallback projection"
    );
    assert!(
        !dec_cleared
            .drafts
            .contains_key(crate::workspace::NO_SESSION_DRAFT_ID),
        "cleared __no_session_draft__ slot must be skipped"
    );
    assert_eq!(
        dec_room
            .drafts
            .get(crate::workspace::NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("fallback 2"),
        "fallback __no_session_draft__ must skip full and cleared tabs and land on tab 2"
    );
    assert!(
        dec_cleared.drafts.get("ses_r16_cap").map(String::as_str) == Some("fallback 1")
            || dec_room.drafts.get("ses_r16_cap").map(String::as_str) == Some("fallback 1"),
        "second fallback draft must land on an eligible tab with room"
    );

    // Joint destination packing (A and B both have 23 drafts, B already
    // holds key S; both closed drafts for S fit: __no_session_draft__ in B, S in A).
    let mut r17_pack = draft_state();
    let mut pack_a = closed("ses_r17_pack", "");
    pack_a.drafts.clear();
    pack_a.active_session_id = None;
    for i in 0..23 {
        pack_a
            .drafts
            .insert(format!("ses_pa_{i:02}"), format!("pa {i}"));
    }
    let mut pack_b = closed("ses_r17_pack", "");
    pack_b.drafts.clear();
    pack_b.occurrence = 1;
    pack_b.active_session_id = None;
    for i in 0..22 {
        pack_b
            .drafts
            .insert(format!("ses_pb_{i:02}"), format!("pb {i}"));
    }
    pack_b
        .drafts
        .insert("ses_r17_pack".into(), "existing B".into());
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(pack_a.clone()), Tab::Workspace(pack_b)],
        active: Some(0),
    });
    ui.ready = true;
    ui.closed = vec![
        closed("ses_r17_pack", "pack closed 1"),
        closed("ses_r17_pack", "pack closed 2"),
    ];
    ui.closed_restored = vec![Default::default(), Default::default()];
    ui.closed_derived_from = vec![Default::default(), Default::default()];
    ui.closed_pending_deleted.push((
        crate::workspace::state::ProjectScope::from_workspace(&pack_a),
        "ses_r17_pack".into(),
    ));
    r17_pack.workspace = Some(ui);
    let snap_pack = r17_pack.workspace.as_ref().unwrap().snapshot();
    let bytes_pack = crate::workspace::encode(&snap_pack).unwrap();
    let dec_pack = crate::workspace::decode(&bytes_pack).unwrap();
    let Tab::Workspace(da) = &dec_pack.tabs[0] else {
        panic!("expected A");
    };
    let Tab::Workspace(db) = &dec_pack.tabs[1] else {
        panic!("expected B");
    };
    assert_eq!(da.drafts.len(), crate::workspace::MAX_DRAFTS);
    assert_eq!(db.drafts.len(), crate::workspace::MAX_DRAFTS);
    assert_eq!(
        db.drafts
            .get(crate::workspace::NO_SESSION_DRAFT_ID)
            .map(String::as_str),
        Some("pack closed 2"),
        "joint packing must put __no_session_draft__ into B (which already owns S)"
    );
    assert_eq!(
        da.drafts.get("ses_r17_pack").map(String::as_str),
        Some("pack closed 1"),
        "joint packing must preserve A's free S slot for the second closed draft"
    );

    // When A is the ONLY tab of the project and its close was deferred,
    // background poll_pending_deleted must keep recovery pending rather than depositing drafts
    // onto closing_deferred A; once sibling B opens, poll deposits them onto B so closing A
    // and restarting keeps them on B.
    let mut r17_b2 = draft_state();
    let mut sole_a = closed("ses_r17_sole", "");
    sole_a.drafts.clear();
    sole_a.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(sole_a)],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0].pending_deleted.insert("ses_r17_sole".into());
    ui.closed = vec![
        closed("ses_r17_sole", "sole closed 1"),
        closed("ses_r17_sole", "sole closed 2"),
    ];
    ui.closed_restored = vec![Default::default(), Default::default()];
    ui.closed_derived_from = vec![Default::default(), Default::default()];
    r17_b2.workspace = Some(ui);
    r17_b2.show_launcher();
    crate::workspace::state::tabs::close_with_uuid(&mut r17_b2, "tab-0", &mut tx, || None);
    assert_eq!(r17_b2.workspace.as_ref().unwrap().entries.len(), 1);
    // Background poll with no surviving sibling must NOT deposit onto closing_deferred A.
    assert!(!crate::workspace::state::drafts::poll_pending_deleted(
        &mut r17_b2
    ));
    let Tab::Workspace(a_still_clean) = &r17_b2.workspace.as_ref().unwrap().entries[0].saved else {
        panic!("expected sole A");
    };
    assert!(
        a_still_clean.drafts.is_empty(),
        "poll must not deposit recovered drafts onto sole closing_deferred tab A"
    );
    // Now open sibling B -> poll deposits both drafts onto B, then closing A keeps them on B.
    new_tab(&mut r17_b2, &mut tx);
    if let Some(l) = r17_b2.screen.launcher_mut() {
        l.pending = false;
    }
    opened(
        &mut r17_b2,
        &Project {
            id: "proj-r17-b".into(),
            path: "/fixture".into(),
            temporary: false,
        },
    );
    assert!(crate::workspace::state::drafts::poll_pending_deleted(
        &mut r17_b2
    ));
    close(&mut r17_b2, "tab-0", &mut tx);
    let snap_sole = r17_b2.workspace.as_ref().unwrap().snapshot();
    let bytes_sole = crate::workspace::encode(&snap_sole).unwrap();
    let mut hyd_sole = Ui::new();
    hyd_sole.hydrate(crate::workspace::decode(&bytes_sole).unwrap());
    assert_eq!(hyd_sole.entries.len(), 1);
    let Tab::Workspace(b_surv) = &hyd_sole.entries[0].saved else {
        panic!("expected surviving B");
    };
    let mut sole_texts: Vec<&str> = b_surv
        .drafts
        .iter()
        .filter(|(k, _)| crate::workspace::is_local_draft_id(k))
        .map(|(_, v)| v.as_str())
        .collect();
    sole_texts.sort_unstable();
    assert_eq!(
        sole_texts,
        vec!["sole closed 1", "sole closed 2"],
        "opening B after deferred close of sole tab A must route drafts onto B across restart"
    );

    // When two tabs A and B both have deferred closes while C stays open,
    // neither A nor B is selected as a recovery destination across consecutive polls -> both
    // route drafts exclusively onto surviving tab C.
    let mut r16_m1 = draft_state();
    let mut ma16 = closed("ses_r16_multi_a", "from A multi");
    ma16.active_session_id = None;
    let mut mb16 = closed("ses_r16_multi_b", "from B multi");
    mb16.occurrence = 1;
    mb16.active_session_id = None;
    let mut mc16 = closed("ses_r16_multi_c", "");
    mc16.drafts.clear();
    mc16.occurrence = 2;
    mc16.active_session_id = None;
    let mut ui = Ui::new();
    ui.hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![
            Tab::Workspace(ma16),
            Tab::Workspace(mb16),
            Tab::Workspace(mc16),
        ],
        active: Some(0),
    });
    ui.ready = true;
    ui.entries[0]
        .pending_deleted
        .insert("ses_r16_multi_a".into());
    ui.entries[1]
        .pending_deleted
        .insert("ses_r16_multi_b".into());
    ui.closed = vec![
        closed("ses_r16_multi_a", "closed multi a"),
        closed("ses_r16_multi_b", "closed multi b"),
    ];
    ui.closed_restored = vec![Default::default(), Default::default()];
    ui.closed_derived_from = vec![Default::default(), Default::default()];
    r16_m1.workspace = Some(ui);
    r16_m1.show_launcher();
    crate::workspace::state::tabs::close_with_uuid(&mut r16_m1, "tab-0", &mut tx, || None);
    crate::workspace::state::tabs::close_with_uuid(&mut r16_m1, "tab-1", &mut tx, || None);
    assert_eq!(r16_m1.workspace.as_ref().unwrap().entries.len(), 3);
    assert!(crate::workspace::state::drafts::poll_pending_deleted(
        &mut r16_m1
    ));
    let Tab::Workspace(surviving_c) = &r16_m1.workspace.as_ref().unwrap().entries[2].saved else {
        panic!("expected surviving workspace C");
    };
    let mut c_texts: Vec<&str> = surviving_c
        .drafts
        .iter()
        .filter(|(k, _)| crate::workspace::is_local_draft_id(k))
        .map(|(_, v)| v.as_str())
        .collect();
    c_texts.sort_unstable();
    assert_eq!(
        c_texts,
        vec![
            "closed multi a",
            "closed multi b",
            "from A multi",
            "from B multi"
        ],
        "consecutive recoveries with two deferred-closing tabs must route every draft onto surviving C"
    );
}
