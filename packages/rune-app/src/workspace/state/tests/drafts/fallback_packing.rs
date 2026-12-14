use super::*;

#[test]
fn convergence_review_window_receipt_cap_leaves_room_for_deferred_closed_draft() {
    use crate::workspace::{MAX_DRAFTS, NO_SESSION_DRAFT_ID, SavedPrompt, decode, encode_for_save};

    let receipt = |index: usize| SavedPrompt {
        id: format!("msg_{index:02}"),
        draft_fingerprint: None,
    };
    let mut open = closed("ses_current", "current draft");
    open.view
        .pending_prompts
        .insert("ses_current".into(), receipt(0));
    let mut archive = closed("ses_01", "archived draft");
    archive.occurrence = 1;
    archive
        .drafts
        .insert("ses_gone".into(), "older unsent".into());
    for i in 1..=MAX_DRAFTS {
        archive
            .view
            .pending_prompts
            .insert(format!("ses_{i:02}"), receipt(i));
    }
    let mut ui = Ui::new();
    ui.entries[0] = entry("tab-0".into(), Tab::Workspace(open));
    ui.fixture_push_closed(archive, false);
    let deferred = closed("ses_gone", "unsent");
    ui.closed_pending_deleted
        .push((ProjectScope::from_workspace(&deferred), "ses_gone".into()));
    ui.fixture_push_closed(deferred, false);

    let (bytes, partial) = encode_for_save(&ui.snapshot()).unwrap();
    assert!(!partial);
    let restored = decode(&bytes).unwrap();
    let [Tab::Workspace(open), Tab::Workspace(archive)] = restored.tabs.as_slice() else {
        panic!("expected open tab and archive")
    };
    assert_eq!(open.view.pending_prompts["ses_current"].id, "msg_00");
    assert_eq!(archive.view.pending_prompts.len(), MAX_DRAFTS - 1);
    assert!(!archive.view.pending_prompts.contains_key("ses_01"));
    assert_eq!(archive.drafts["ses_01"], "archived draft");
    assert_eq!(
        open.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
        Some("unsent")
    );
    assert_eq!(archive.drafts["ses_gone"], "older unsent");
    let mut copies: Vec<_> = [open, archive]
        .into_iter()
        .flat_map(|w| w.drafts.values().map(String::as_str))
        .collect();
    copies.sort_unstable();
    assert_eq!(
        copies,
        ["archived draft", "current draft", "older unsent", "unsent"]
    );
}

#[test]
fn convergence_evicted_archive_still_needs_a_deferred_draft_slot() {
    use crate::workspace::{MAX_SAVED_ARCHIVES, decode, encode_for_save};

    let mut ui = Ui::new();
    ui.entries[0] = entry(
        "tab-0".into(),
        Tab::Workspace(closed("ses_current", "current")),
    );
    let mut oldest = closed("ses_gone", "unsent");
    oldest.view.archived_for_prompt_receipts = true;
    ui.closed_pending_deleted
        .push((ProjectScope::from_workspace(&oldest), "ses_gone".into()));
    ui.fixture_push_closed(oldest, false);
    for i in 0..MAX_SAVED_ARCHIVES {
        let mut newer = closed("ses_other", "other");
        newer.folder = format!("/other-{i}");
        newer.view.archived_for_prompt_receipts = true;
        ui.fixture_push_closed(newer, false);
    }

    let (bytes, partial) = encode_for_save(&ui.snapshot()).unwrap();
    assert!(partial);
    let restored = decode(&bytes).unwrap();
    assert_eq!(restored.tabs.len(), 1 + MAX_SAVED_ARCHIVES);
    assert!(
        matches!(&restored.tabs[0], Tab::Workspace(w) if w.drafts.values().any(|text| text == "unsent"))
    );
}

fn near_limit_with_expansion() -> Ui {
    use crate::workspace::{MAX_DRAFT, MAX_STRINGS, SavedPrompt, snapshot_string_units};

    let mut a = closed("ses_current", "draft");
    for id in ["one", "two", "pad"] {
        a.drafts.insert(id.into(), "x".repeat(MAX_DRAFT));
    }
    let mut b = closed("ses_sent", "unconfirmed");
    b.occurrence = 1;
    b.view.pending_prompts.insert(
        "ses_sent".into(),
        SavedPrompt {
            id: "msg_sent".into(),
            draft_fingerprint: None,
        },
    );
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries = vec![
        entry("tab-0".into(), Tab::Workspace(a)),
        entry("tab-1".into(), Tab::Workspace(b)),
    ];
    let excess = snapshot_string_units(&ui.snapshot()).unwrap() - MAX_STRINGS;
    let Tab::Workspace(a) = &mut ui.entries[0].saved else {
        unreachable!()
    };
    // Leave 35 units for drafts, of which the optional branch would consume 25.
    a.drafts
        .get_mut("pad")
        .unwrap()
        .truncate(MAX_DRAFT - excess - 35);
    a.view.expanded_session_ids.insert("p".repeat(25));
    ui
}

#[test]
fn expansion_budget_preserves_both_deferred_drafts_and_receipt() {
    let mut ui = near_limit_with_expansion();
    let mut newer = closed("ses_s", "abcdefghij");
    newer.attachment_drafts.insert("ses_s".into());
    ui.closed_pending_deleted
        .push((ProjectScope::from_workspace(&newer), "ses_s".into()));
    ui.fixture_push_closed(closed("ses_s", "0123456789"), false);
    ui.fixture_push_closed(newer, false);

    let (bytes, partial) = crate::workspace::encode_for_save(&ui.snapshot()).unwrap();
    assert!(!partial);
    let restored = crate::workspace::decode(&bytes).unwrap();
    let [Tab::Workspace(a), Tab::Workspace(b)] = restored.tabs.as_slice() else {
        panic!("expected both tabs")
    };
    assert_eq!(b.view.pending_prompts["ses_sent"].id, "msg_sent");
    // Both session slots fit exactly (20 + 15); a new-conversation slot would not.
    let mut bundles = [a, b].map(|w| {
        (
            w.drafts.get("ses_s").map(String::as_str),
            w.attachment_drafts.contains("ses_s"),
        )
    });
    bundles.sort_unstable();
    assert_eq!(
        bundles,
        [(Some("0123456789"), false), (Some("abcdefghij"), true)]
    );
}

#[test]
fn expansion_budget_allows_attachment_only_when_the_draft_fits() {
    let mut s = init();
    s.workspace = Some(near_limit_with_expansion());
    s.draft = TextEdit::new("draft");
    assert!(
        s.composer
            .draft
            .attach(crate::composer::draft::Attachment::Project {
                name: "report.txt".into(),
                path: "./report.txt".into(),
                uri: "file:///fixture/report.txt".into(),
                directory: false,
            })
    );
    // The attachment marker costs 11 units, one more than remains with expansion.
    assert!(attachment_draft_admissible(&s));
    s.draft = TextEdit::new("x".repeat(30));
    assert!(!attachment_draft_admissible(&s));
}

#[test]
fn fallback_packing_respects_tab_quotas_and_global_string_budget() {
    use crate::workspace::NO_SESSION_DRAFT_ID;

    // (all-full): // (a) All tabs at 24/24: fallback must insert 0 over-quota drafts and preserve all 24 existing.
    // (b) A at 23/24, B at 22/24, 3 closed drafts for S: __no_session_draft__ goes to B, S goes to
    // both A and B, preserving ALL 3 drafts.
    // (c) Surviving A at 23/24, closing_deferred B at 23/24 (already owns S), 2 closed drafts for
    // S: __no_session_draft__ goes to B, S goes to A, preserving BOTH drafts.
    {
        // (a) All tabs full
        let mut full_a = closed("ses_r18_full", "");
        full_a.drafts.clear();
        full_a.active_session_id = None;
        let mut full_b = closed("ses_r18_full", "");
        full_b.drafts.clear();
        full_b.occurrence = 1;
        full_b.active_session_id = None;
        for i in 0..crate::workspace::MAX_DRAFTS {
            full_a
                .drafts
                .insert(format!("ses_fa_{i:02}"), format!("fa {i}"));
            full_b
                .drafts
                .insert(format!("ses_fb_{i:02}"), format!("fb {i}"));
        }
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(full_a.clone()), Tab::Workspace(full_b)],
            active: Some(0),
        });
        ui.ready = true;
        ui.closed = vec![closed("ses_r18_full", "cannot fit")];
        ui.closed_restored = vec![Default::default()];
        ui.closed_derived_from = vec![Default::default()];
        ui.closed_pending_deleted.push((
            crate::workspace::state::ProjectScope::from_workspace(&full_a),
            "ses_r18_full".into(),
        ));
        let snap = ui.snapshot();
        assert!(crate::workspace::encode(&snap).is_ok());
        for (i, tab) in snap.tabs.iter().enumerate() {
            let Tab::Workspace(w) = tab else {
                panic!("expected workspace {i}");
            };
            assert_eq!(w.drafts.len(), crate::workspace::MAX_DRAFTS);
            assert!(!w.drafts.contains_key(NO_SESSION_DRAFT_ID));
            assert!(!w.drafts.contains_key("ses_r18_full"));
        }

        // (b) A 23/24, B 22/24, 3 closed drafts for S -> all 3 preserved
        let mut a23 = closed("ses_r18_max", "");
        a23.drafts.clear();
        a23.active_session_id = None;
        for i in 0..(crate::workspace::MAX_DRAFTS - 1) {
            a23.drafts
                .insert(format!("ses_a23_{i:02}"), format!("a {i}"));
        }
        let mut b22 = closed("ses_r18_max", "");
        b22.drafts.clear();
        b22.occurrence = 1;
        b22.active_session_id = None;
        for i in 0..(crate::workspace::MAX_DRAFTS - 2) {
            b22.drafts
                .insert(format!("ses_b22_{i:02}"), format!("b {i}"));
        }
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a23.clone()), Tab::Workspace(b22)],
            active: Some(0),
        });
        ui.ready = true;
        ui.closed = vec![
            closed("ses_r18_max", "max 1"),
            closed("ses_r18_max", "max 2"),
            closed("ses_r18_max", "max 3"),
        ];
        ui.closed_restored = vec![Default::default(); 3];
        ui.closed_derived_from = vec![Default::default(); 3];
        ui.closed_pending_deleted.push((
            crate::workspace::state::ProjectScope::from_workspace(&a23),
            "ses_r18_max".into(),
        ));
        let snap = ui.snapshot();
        assert!(crate::workspace::encode(&snap).is_ok());
        let Tab::Workspace(wa) = &snap.tabs[0] else {
            panic!("tab A");
        };
        let Tab::Workspace(wb) = &snap.tabs[1] else {
            panic!("tab B");
        };
        assert_eq!(wa.drafts.len(), crate::workspace::MAX_DRAFTS);
        assert_eq!(wb.drafts.len(), crate::workspace::MAX_DRAFTS);
        assert!(wb.drafts.contains_key(NO_SESSION_DRAFT_ID));
        assert!(wa.drafts.contains_key("ses_r18_max"));
        assert!(wb.drafts.contains_key("ses_r18_max"));

        // (c) Surviving A 23/24 + closing_deferred B 23/24 (already owns S) + 2 closed drafts -> both kept
        let mut a_surv = closed("ses_r18_def", "");
        a_surv.drafts.clear();
        a_surv.active_session_id = None;
        for i in 0..(crate::workspace::MAX_DRAFTS - 1) {
            a_surv
                .drafts
                .insert(format!("ses_as_{i:02}"), format!("as {i}"));
        }
        let mut b_def = closed("ses_r18_def", "b owns s");
        b_def.occurrence = 1;
        b_def.active_session_id = None;
        for i in 0..(crate::workspace::MAX_DRAFTS - 2) {
            b_def
                .drafts
                .insert(format!("ses_bd_{i:02}"), format!("bd {i}"));
        }
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a_surv.clone()), Tab::Workspace(b_def)],
            active: Some(0),
        });
        ui.ready = true;
        ui.entries[1].closing_deferred = true;
        ui.closed = vec![
            closed("ses_r18_def", "def 1"),
            closed("ses_r18_def", "def 2"),
        ];
        ui.closed_restored = vec![Default::default(); 2];
        ui.closed_derived_from = vec![Default::default(); 2];
        ui.closed_pending_deleted.push((
            crate::workspace::state::ProjectScope::from_workspace(&a_surv),
            "ses_r18_def".into(),
        ));
        let snap = ui.snapshot();
        assert!(crate::workspace::encode(&snap).is_ok());
        let Tab::Workspace(wa) = &snap.tabs[0] else {
            panic!("tab A");
        };
        let Tab::Workspace(wb) = &snap.tabs[1] else {
            panic!("tab B");
        };
        assert_eq!(
            wa.drafts.get("ses_r18_def").map(String::as_str),
            Some("def 1")
        );
        assert_eq!(
            wb.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
            Some("def 2")
        );
    }

    // Global v1 budget protection — when existing drafts sit just under
    // MAX_STRINGS, fallback projection must reject an oversized closed draft rather than causing
    // encode_for_save to evict an existing ordinary draft.
    {
        let mut tab = closed("ses_r18_budget", "");
        tab.drafts.clear();
        tab.active_session_id = None;
        let chunk = "x".repeat(30_000);
        for i in 0..3 {
            tab.drafts.insert(format!("ses_keep_{i:02}"), chunk.clone());
        }
        let mut probe_ui = Ui::new();
        probe_ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(tab.clone())],
            active: Some(0),
        });
        let base_units = crate::workspace::snapshot_string_units(&probe_ui.snapshot()).unwrap();
        let remaining_units = crate::workspace::MAX_STRINGS.saturating_sub(base_units);
        let pad_len = remaining_units.saturating_sub(200);
        assert!(pad_len > 0 && pad_len <= crate::workspace::MAX_DRAFT);
        tab.drafts
            .insert("ses_keep_pad".into(), "p".repeat(pad_len));

        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(tab.clone())],
            active: Some(0),
        });
        ui.ready = true;
        ui.closed = vec![closed("ses_r18_budget", &"z".repeat(2_000))];
        ui.closed_restored = vec![Default::default()];
        ui.closed_derived_from = vec![Default::default()];
        ui.closed_pending_deleted.push((
            crate::workspace::state::ProjectScope::from_workspace(&tab),
            "ses_r18_budget".into(),
        ));
        let snap = ui.snapshot();
        let (bytes, partial) = crate::workspace::encode_for_save(&snap).unwrap();
        assert!(
            !partial,
            "fallback projection must never push snapshot over v1 global budget"
        );
        let decoded = crate::workspace::decode(&bytes).unwrap();
        let Tab::Workspace(w) = &decoded.tabs[0] else {
            panic!("expected workspace");
        };
        for i in 0..3 {
            assert!(
                w.drafts.contains_key(&format!("ses_keep_{i:02}")),
                "existing ordinary draft ses_keep_{i:02} must NOT be evicted by fallback"
            );
        }
        assert!(
            w.drafts.contains_key("ses_keep_pad"),
            "existing ordinary draft ses_keep_pad must NOT be evicted by fallback"
        );
        assert!(
            !w.drafts.contains_key(NO_SESSION_DRAFT_ID),
            "oversized fallback must be dropped instead of evicting existing drafts"
        );
    }
}

#[test]
fn fallback_packing_maximizes_encodable_drafts_under_utf16_budget() {
    use crate::workspace::NO_SESSION_DRAFT_ID;

    // Maximize genuinely encodable fallback drafts under MAX_STRINGS.
    // Two tabs each have 1 free slot, two 10-char closed drafts for `ses_s` (5 chars), and 35
    // UTF-16 units remain: `__no_session_draft__` (20+10=30) would leave only 5 units (keeping 1),
    // whereas `ses_s` on both tabs takes 15+15=30 <= 35 (keeping BOTH).
    {
        let mut a = closed("ses_s", "");
        a.drafts.clear();
        a.active_session_id = None;
        let mut b = closed("ses_s", "");
        b.drafts.clear();
        b.occurrence = 1;
        b.active_session_id = None;
        // Fill 3 large drafts on A + 1 pad draft on A, plus 23 small drafts across A & B so each
        // tab has 1 slot left and exactly 35 UTF-16 units remain under MAX_STRINGS.
        let chunk = "x".repeat(30_000);
        for i in 0..3 {
            a.drafts.insert(format!("ses_ba_{i:02}"), chunk.clone());
        }
        for i in 3..(crate::workspace::MAX_DRAFTS - 2) {
            a.drafts.insert(format!("ses_ba_{i:02}"), "a".into());
        }
        for i in 0..(crate::workspace::MAX_DRAFTS - 1) {
            b.drafts.insert(format!("ses_bb_{i:02}"), "b".into());
        }
        a.drafts.insert("ses_ba_pad".into(), "p".into());
        let mut probe_ui = Ui::new();
        probe_ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a.clone()), Tab::Workspace(b.clone())],
            active: Some(0),
        });
        let base_units = crate::workspace::snapshot_string_units(&probe_ui.snapshot()).unwrap();
        let remaining_units = crate::workspace::MAX_STRINGS.saturating_sub(base_units);
        let extra_pad = remaining_units.saturating_sub(35);
        a.drafts
            .insert("ses_ba_pad".into(), "p".repeat(1 + extra_pad));

        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a.clone()), Tab::Workspace(b)],
            active: Some(0),
        });
        ui.ready = true;
        ui.closed = vec![closed("ses_s", "0123456789"), closed("ses_s", "abcdefghij")];
        ui.closed_restored = vec![Default::default(); 2];
        ui.closed_derived_from = vec![Default::default(); 2];
        ui.closed_pending_deleted.push((
            crate::workspace::state::ProjectScope::from_workspace(&a),
            "ses_s".into(),
        ));
        let snap = ui.snapshot();
        assert!(crate::workspace::encode(&snap).is_ok());
        let Tab::Workspace(wa) = &snap.tabs[0] else {
            panic!("tab A");
        };
        let Tab::Workspace(wb) = &snap.tabs[1] else {
            panic!("tab B");
        };
        assert_eq!(
            wa.drafts.get("ses_s").map(String::as_str),
            Some("abcdefghij")
        );
        assert_eq!(
            wb.drafts.get("ses_s").map(String::as_str),
            Some("0123456789")
        );
        assert!(!wa.drafts.contains_key(NO_SESSION_DRAFT_ID));
        assert!(!wb.drafts.contains_key(NO_SESSION_DRAFT_ID));

        // Single tab with 2 free slots and 45 UTF-16 units remaining.
        // Newest draft = 1-char text + attachment marker (41 units under __no_session_draft__,
        // 11 units under ses_s). Older draft = 10-char text (30 units under __no_session_draft__,
        // 15 units under ses_s). Reversing the assignment keeps BOTH (30 + 11 = 41 <= 45).
        let mut single = closed("ses_s", "");
        single.drafts.clear();
        single.active_session_id = None;
        let chunk = "x".repeat(30_000);
        for i in 0..3 {
            single
                .drafts
                .insert(format!("ses_sg_{i:02}"), chunk.clone());
        }
        for i in 3..(crate::workspace::MAX_DRAFTS - 3) {
            single.drafts.insert(format!("ses_sg_{i:02}"), "a".into());
        }
        single.drafts.insert("ses_sg_pad".into(), "p".into());
        let mut probe_single = Ui::new();
        probe_single.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(single.clone())],
            active: Some(0),
        });
        let single_base =
            crate::workspace::snapshot_string_units(&probe_single.snapshot()).unwrap();
        let single_rem = crate::workspace::MAX_STRINGS.saturating_sub(single_base);
        let single_pad = single_rem.saturating_sub(45);
        single
            .drafts
            .insert("ses_sg_pad".into(), "p".repeat(1 + single_pad));
        let older_closed = closed("ses_s", "0123456789");
        let mut newest_att = closed("ses_s", "a");
        newest_att.attachment_drafts.insert("ses_s".into());
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(single.clone())],
            active: Some(0),
        });
        ui.ready = true;
        ui.closed = vec![older_closed, newest_att];
        ui.closed_restored = vec![Default::default(); 2];
        ui.closed_derived_from = vec![Default::default(); 2];
        ui.closed_pending_deleted.push((
            crate::workspace::state::ProjectScope::from_workspace(&single),
            "ses_s".into(),
        ));
        let snap = ui.snapshot();
        assert!(crate::workspace::encode(&snap).is_ok());
        let Tab::Workspace(ws) = &snap.tabs[0] else {
            panic!("single tab");
        };
        assert_eq!(
            ws.drafts.get(NO_SESSION_DRAFT_ID).map(String::as_str),
            Some("0123456789"),
            "older text-only draft must take __no_session_draft__ so both drafts fit"
        );
        assert_eq!(
            ws.drafts.get("ses_s").map(String::as_str),
            Some("a"),
            "newest draft with attachment marker must take ses_s so both drafts fit"
        );
        assert!(ws.attachment_drafts.contains("ses_s"));

        // With equal kept/surviving counts, priority of kept drafts must
        // outrank `used_no_session`. With 40 UTF-16 units remaining, newest draft (20-char text +
        // attachment marker) costs 30 under `ses_s` and 60 under `__no_session_draft__`; older
        // draft (15-char text) costs 35 under `__no_session_draft__`. Keeping newest under `ses_s`
        // (30 units) preserves the higher-priority draft AND leaves 10 units for another pending
        // deleted session `ses_o` costing 8 units (`ses_o` + "xyz").
        let mut prio_tab = closed("ses_s", "");
        prio_tab.drafts.clear();
        prio_tab.active_session_id = None;
        for i in 0..3 {
            prio_tab
                .drafts
                .insert(format!("ses_pr_{i:02}"), chunk.clone());
        }
        for i in 3..(crate::workspace::MAX_DRAFTS - 4) {
            prio_tab.drafts.insert(format!("ses_pr_{i:02}"), "a".into());
        }
        prio_tab.drafts.insert("ses_pr_pad".into(), "p".into());
        let mut probe_prio = Ui::new();
        probe_prio.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(prio_tab.clone())],
            active: Some(0),
        });
        let prio_base = crate::workspace::snapshot_string_units(&probe_prio.snapshot()).unwrap();
        let prio_rem = crate::workspace::MAX_STRINGS.saturating_sub(prio_base);
        let prio_pad = prio_rem.saturating_sub(40);
        prio_tab
            .drafts
            .insert("ses_pr_pad".into(), "p".repeat(1 + prio_pad));
        let older_15 = closed("ses_s", "123456789012345");
        let mut newest_20_att = closed("ses_s", "abcdefghijklmnopqrst");
        newest_20_att.attachment_drafts.insert("ses_s".into());
        let other_8 = closed("ses_o", "xyz");
        let scope_prio = crate::workspace::state::ProjectScope::from_workspace(&prio_tab);
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(prio_tab)],
            active: Some(0),
        });
        ui.ready = true;
        ui.closed = vec![older_15, newest_20_att, other_8];
        ui.closed_restored = vec![Default::default(); 3];
        ui.closed_derived_from = vec![Default::default(); 3];
        ui.closed_pending_deleted
            .push((scope_prio.clone(), "ses_s".into()));
        ui.closed_pending_deleted.push((scope_prio, "ses_o".into()));
        let snap = ui.snapshot();
        assert!(crate::workspace::encode(&snap).is_ok());
        let Tab::Workspace(wp) = &snap.tabs[0] else {
            panic!("prio tab");
        };
        assert_eq!(
            wp.drafts.get("ses_s").map(String::as_str),
            Some("abcdefghijklmnopqrst"),
            "newest draft must win over an older draft in __no_session_draft__ when kept counts tie"
        );
        assert!(wp.attachment_drafts.contains("ses_s"));
        assert!(!wp.drafts.contains_key(NO_SESSION_DRAFT_ID));
        assert_eq!(
            wp.drafts.get("ses_o").map(String::as_str),
            Some("xyz"),
            "saving 5 units by keeping newest under ses_s must leave room for ses_o"
        );

        // Maximize kept count even when skipping a larger newest draft allows
        // keeping more smaller drafts. Two tabs with 3 free slots total (2 ses_s + 1 local),
        // 75 UTF-16 units remaining, and 4 closed drafts costing 40, 15, 15, 15 under `ses_s`
        // (newest first): skipping the 40-unit draft keeps all 3 small drafts in 60 <= 75 units.
        let mut max_a = closed("ses_s", "");
        max_a.drafts.clear();
        max_a.active_session_id = None;
        let mut max_b = closed("ses_s", "");
        max_b.drafts.clear();
        max_b.occurrence = 1;
        max_b.active_session_id = None;
        for i in 0..3 {
            max_a.drafts.insert(format!("ses_ma_{i:02}"), chunk.clone());
        }
        for i in 3..(crate::workspace::MAX_DRAFTS - 3) {
            max_a.drafts.insert(format!("ses_ma_{i:02}"), "a".into());
        }
        for i in 0..(crate::workspace::MAX_DRAFTS - 1) {
            max_b.drafts.insert(format!("ses_mb_{i:02}"), "b".into());
        }
        max_a.drafts.insert("ses_ma_pad".into(), "p".into());
        let mut probe_max = Ui::new();
        probe_max.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(max_a.clone()), Tab::Workspace(max_b.clone())],
            active: Some(0),
        });
        let max_base = crate::workspace::snapshot_string_units(&probe_max.snapshot()).unwrap();
        let max_rem = crate::workspace::MAX_STRINGS.saturating_sub(max_base);
        let max_pad = max_rem.saturating_sub(75);
        max_a
            .drafts
            .insert("ses_ma_pad".into(), "p".repeat(1 + max_pad));
        let scope_max = crate::workspace::state::ProjectScope::from_workspace(&max_a);
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(max_a), Tab::Workspace(max_b)],
            active: Some(0),
        });
        ui.ready = true;
        // `ui.closed` is oldest-first; recovery iterates newest-first (`big_40`, `small_1`,
        // `small_2`, `small_3`).
        ui.closed = vec![
            closed("ses_s", "small_0003"),
            closed("ses_s", "small_0002"),
            closed("ses_s", "small_0001"),
            closed("ses_s", &"B".repeat(35)),
        ];
        ui.closed_restored = vec![Default::default(); 4];
        ui.closed_derived_from = vec![Default::default(); 4];
        ui.closed_pending_deleted.push((scope_max, "ses_s".into()));
        let snap = ui.snapshot();
        assert!(crate::workspace::encode(&snap).is_ok());
        let Tab::Workspace(wma) = &snap.tabs[0] else {
            panic!("tab max_a");
        };
        let Tab::Workspace(wmb) = &snap.tabs[1] else {
            panic!("tab max_b");
        };
        let mut preserved: Vec<&str> = Vec::new();
        for key in [NO_SESSION_DRAFT_ID, "ses_s"] {
            if let Some(t) = wma.drafts.get(key) {
                preserved.push(t.as_str());
            }
            if let Some(t) = wmb.drafts.get(key) {
                preserved.push(t.as_str());
            }
        }
        preserved.sort_unstable();
        assert_eq!(
            preserved,
            vec!["small_0001", "small_0002", "small_0003"],
            "fallback packer must skip the 40-unit draft to keep all 3 smaller drafts (60 <= 75)"
        );
    }
}
