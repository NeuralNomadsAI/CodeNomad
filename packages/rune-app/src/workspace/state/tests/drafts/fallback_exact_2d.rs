use super::*;
use crate::composer::draft_storage::SavedParts;
use crate::workspace::NO_SESSION_DRAFT_ID;
use serde_json::json;

fn make_parts(len: usize) -> SavedParts {
    SavedParts::decode(&json!({
        "complete": true,
        "parts": [{"type": "pasted", "id": "1", "text": "p".repeat(len)}]
    }))
    .unwrap()
}

#[test]
fn fallback_exact_2d_budget_tradeoff_and_slot_permutation() {
    // (2D budget tradeoff): Two tabs (no local slot), budgets 40 UTF-16 units
    // and 500 JSON bytes, four closed drafts for `ses_s` with exact (units, bytes) costs
    // (5, 475), (35, 41), (20, 240), (20, 240). Only the last two fit both budgets simultaneously
    // (40 units, 480 bytes).
    {
        let mut a = closed("ses_s", "");
        a.drafts.clear();
        a.active_session_id = None;
        a.drafts
            .insert(NO_SESSION_DRAFT_ID.into(), "occupied".into());
        a.attachment_drafts.insert("ses_2d_b0".into());
        a.attachment_parts
            .insert("ses_2d_b0".into(), make_parts(250 * 1024));
        a.attachment_drafts.insert("ses_2d_b1".into());
        a.attachment_parts
            .insert("ses_2d_b1".into(), make_parts(250 * 1024));
        a.attachment_drafts.insert("ses_2d_b2".into());
        a.attachment_parts
            .insert("ses_2d_b2".into(), make_parts(250 * 1024));
        a.attachment_drafts.insert("ses_2d_bpad".into());
        a.attachment_parts
            .insert("ses_2d_bpad".into(), make_parts(1));
        let chunk = "x".repeat(30_000);
        for i in 0..3 {
            a.drafts.insert(format!("ses_2d_u{i}"), chunk.clone());
        }
        a.drafts.insert("ses_2d_upad".into(), "u".into());

        let mut b = closed("ses_s", "");
        b.drafts.clear();
        b.occurrence = 1;
        b.active_session_id = None;
        b.drafts.insert("ses_2d_keep_b".into(), "b".into());
        b.attachment_drafts.insert("ses_2d_keep_b".into());
        b.attachment_parts
            .insert("ses_2d_keep_b".into(), make_parts(1));

        let mut probe = Ui::new();
        probe.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a.clone()), Tab::Workspace(b.clone())],
            active: Some(0),
        });
        let base_u = crate::workspace::snapshot_string_units(&probe.snapshot()).unwrap();
        let pad_u = crate::workspace::MAX_STRINGS
            .saturating_sub(base_u)
            .saturating_sub(40);
        a.drafts.insert("ses_2d_upad".into(), "u".repeat(1 + pad_u));

        let mut probe_b = Ui::new();
        probe_b.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a.clone()), Tab::Workspace(b.clone())],
            active: Some(0),
        });
        let base_bytes = crate::workspace::encode(&probe_b.snapshot()).unwrap().len();
        let pad_b = crate::workspace::MAX_BYTES
            .saturating_sub(base_bytes)
            .saturating_sub(500);
        a.attachment_parts
            .insert("ses_2d_bpad".into(), make_parts(1 + pad_b));
        let mut verify_probe = Ui::new();
        verify_probe.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a.clone()), Tab::Workspace(b.clone())],
            active: Some(0),
        });
        assert_eq!(
            crate::workspace::MAX_STRINGS
                - crate::workspace::snapshot_string_units(&verify_probe.snapshot()).unwrap(),
            40
        );
        assert_eq!(
            crate::workspace::MAX_BYTES
                - crate::workspace::encode(&verify_probe.snapshot())
                    .unwrap()
                    .len(),
            500
        );

        // Bundle 0 (newest): attachment-only -> 5 UTF-16 units, 475 JSON bytes.
        let mut b0 = closed("ses_s", "");
        b0.drafts.clear();
        b0.attachment_drafts.insert("ses_s".into());
        // With existing containers on both tabs:
        // att_drafts: ,"ses_s" = 8 bytes
        // att_parts: ,"ses_s":{"complete":true,"parts":[{"id":"1","text":"...","type":"pasted"}]}
        // Compute exact pasted text length so b0 adds exactly 475 bytes.
        let parts_overhead = serde_json::to_vec(&make_parts(0).encode()).unwrap().len();
        let b0_len = 475 - (8 + 1 + 7 + 1 + parts_overhead);
        b0.attachment_parts
            .insert("ses_s".into(), make_parts(b0_len));
        // Bundle 1: 30-char text -> 35 UTF-16 units, 41 JSON bytes (1 + 7 + 1 + 32).
        let b1 = closed("ses_s", &"1".repeat(30));
        // Bundles 2 & 3: 10-char text + attachment parts -> 20 UTF-16 units, 240 JSON bytes each.
        // text: ,"ses_s":"0123456789" = 21 bytes; att_drafts: 8 bytes; att_parts: 9 + parts_overhead + len.
        let b23_len = 240 - (21 + 8 + 9 + parts_overhead);
        let mut b2 = closed("ses_s", "pair_two_2");
        b2.attachment_drafts.insert("ses_s".into());
        b2.attachment_parts
            .insert("ses_s".into(), make_parts(b23_len));
        let mut b3 = closed("ses_s", "pair_two_3");
        b3.attachment_drafts.insert("ses_s".into());
        b3.attachment_parts
            .insert("ses_s".into(), make_parts(b23_len));

        let scope = crate::workspace::state::ProjectScope::from_workspace(&a);
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a), Tab::Workspace(b)],
            active: Some(0),
        });
        ui.ready = true;
        // `ui.closed` is oldest-first -> newest-first order is b0, b1, b2, b3.
        ui.closed = vec![b3, b2, b1, b0];
        ui.closed_restored = vec![Default::default(); 4];
        ui.closed_derived_from = vec![Default::default(); 4];
        ui.closed_pending_deleted.push((scope, "ses_s".into()));
        let snap = ui.snapshot();
        assert!(crate::workspace::encode(&snap).is_ok());
        let Tab::Workspace(wa) = &snap.tabs[0] else {
            panic!("tab A");
        };
        let Tab::Workspace(wb) = &snap.tabs[1] else {
            panic!("tab B");
        };
        let mut kept: Vec<&str> = [wa.drafts.get("ses_s"), wb.drafts.get("ses_s")]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        kept.sort_unstable();
        assert_eq!(
            kept,
            vec!["pair_two_2", "pair_two_3"],
            "exact 2D solver must keep both (20, 240) drafts when (5, 475) and (35, 41) cannot pair"
        );
    }

    // (slot permutation): Tab A has empty `attachment_drafts` (+22 bytes if an
    // attachment draft is placed there); Tab B already has non-empty `attachment_drafts` (+1 byte).
    // Newest closed draft has an attachment marker and older closed draft is text-only. With tight
    // MAX_BYTES, swapping Tab A/Tab B saves 21 bytes so BOTH drafts fit.
    {
        let mut a = closed("ses_s", "");
        a.drafts.clear();
        a.active_session_id = None;
        a.drafts
            .insert(NO_SESSION_DRAFT_ID.into(), "occupied".into());

        let mut b = closed("ses_s", "");
        b.drafts.clear();
        b.occurrence = 1;
        b.active_session_id = None;
        b.drafts.insert("ses_keep_b".into(), "b".into());
        for i in 0..4 {
            let k = format!("ses_pad_{i}");
            b.attachment_drafts.insert(k.clone());
            b.attachment_parts.insert(k, make_parts(250 * 1024));
        }
        b.attachment_drafts.insert("ses_pad_tail".into());
        b.attachment_parts
            .insert("ses_pad_tail".into(), make_parts(1));

        let mut newest_att = closed("ses_s", "newest_att");
        newest_att.attachment_drafts.insert("ses_s".into());
        let older_txt = closed("ses_s", "older_text");

        // Exact swapped cost:
        //   Tab A gets older_txt: ,"ses_s":"older_text" = 1 + 7 + 1 + 12 = 21 bytes
        //   Tab B gets newest_att: ,"ses_s":"newest_att" (21) + ,"ses_s" (8) = 29 bytes
        //   Total swapped = 50 bytes. Unswapped (newest_att on Tab A) = 50 + 21 = 71 bytes!
        // Dial remaining JSON bytes to 55 bytes (fits swapped 50, rejects unswapped 71).
        let mut probe = Ui::new();
        probe.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a.clone()), Tab::Workspace(b.clone())],
            active: Some(0),
        });
        let base_bytes = crate::workspace::encode(&probe.snapshot()).unwrap().len();
        let pad_len = crate::workspace::MAX_BYTES
            .saturating_sub(base_bytes)
            .saturating_sub(55);
        b.attachment_parts
            .insert("ses_pad_tail".into(), make_parts(1 + pad_len));
        let mut verify = Ui::new();
        verify.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a.clone()), Tab::Workspace(b.clone())],
            active: Some(0),
        });
        assert_eq!(
            crate::workspace::MAX_BYTES
                - crate::workspace::encode(&verify.snapshot()).unwrap().len(),
            55
        );

        let scope = crate::workspace::state::ProjectScope::from_workspace(&a);
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(a), Tab::Workspace(b)],
            active: Some(0),
        });
        ui.ready = true;
        ui.closed = vec![older_txt, newest_att];
        ui.closed_restored = vec![Default::default(); 2];
        ui.closed_derived_from = vec![Default::default(); 2];
        ui.closed_pending_deleted.push((scope, "ses_s".into()));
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
            Some("older_text"),
            "text-only draft must take Tab A to avoid creating attachmentDrafts container"
        );
        assert!(!wa.attachment_drafts.contains("ses_s"));
        assert_eq!(
            wb.drafts.get("ses_s").map(String::as_str),
            Some("newest_att"),
            "attachment draft must take Tab B to reuse existing attachmentDrafts container"
        );
        assert!(wb.attachment_drafts.contains("ses_s"));
    }
}

#[test]
fn fallback_exact_2d_mixed_surviving_and_deferred_quota() {
    // Two surviving tabs (empty attachment_drafts -> 41 bytes per attachment
    // bundle) + two closing_deferred tabs (non-empty attachment_drafts -> 20 bytes per bundle),
    // two closed attachment drafts for `ses_s`, and 61 bytes remaining: 2 surviving tabs exceed
    // budget (82 > 61), so the exact surviving-quota solver MUST pick 1 surviving + 1 deferred
    // (61 <= 61) instead of falling back to 2 deferred (40).
    {
        let mut s0 = closed("ses_s", "");
        s0.drafts.clear();
        s0.active_session_id = None;
        s0.drafts.insert(NO_SESSION_DRAFT_ID.into(), "occ".into());
        let mut s1 = closed("ses_s", "");
        s1.drafts.clear();
        s1.occurrence = 1;
        s1.active_session_id = None;
        s1.drafts.insert("ses_s1_keep".into(), "x".into());
        let mut d0 = closed("ses_s", "");
        d0.drafts.clear();
        d0.occurrence = 2;
        d0.active_session_id = None;
        d0.drafts.insert("ses_d0_keep".into(), "x".into());
        for i in 0..4 {
            let k = format!("ses_qpad_{i}");
            d0.attachment_drafts.insert(k.clone());
            d0.attachment_parts.insert(k, make_parts(250 * 1024));
        }
        d0.attachment_drafts.insert("ses_qpad_tail".into());
        d0.attachment_parts
            .insert("ses_qpad_tail".into(), make_parts(1));
        let mut d1 = closed("ses_s", "");
        d1.drafts.clear();
        d1.occurrence = 3;
        d1.active_session_id = None;
        d1.drafts.insert("ses_d1_keep".into(), "x".into());
        d1.attachment_drafts.insert("ses_d1_att".into());

        let mut probe = Ui::new();
        probe.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![
                Tab::Workspace(s0.clone()),
                Tab::Workspace(s1.clone()),
                Tab::Workspace(d0.clone()),
                Tab::Workspace(d1.clone()),
            ],
            active: Some(0),
        });
        let base_bytes = crate::workspace::encode(&probe.snapshot()).unwrap().len();
        let pad_len = crate::workspace::MAX_BYTES
            .saturating_sub(base_bytes)
            .saturating_sub(61);
        d0.attachment_parts
            .insert("ses_qpad_tail".into(), make_parts(1 + pad_len));
        let mut verify = Ui::new();
        verify.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![
                Tab::Workspace(s0.clone()),
                Tab::Workspace(s1.clone()),
                Tab::Workspace(d0.clone()),
                Tab::Workspace(d1.clone()),
            ],
            active: Some(0),
        });
        assert_eq!(
            crate::workspace::MAX_BYTES
                - crate::workspace::encode(&verify.snapshot()).unwrap().len(),
            61
        );

        let mut c0 = closed("ses_s", "a");
        c0.attachment_drafts.insert("ses_s".into());
        let mut c1 = closed("ses_s", "b");
        c1.attachment_drafts.insert("ses_s".into());
        let scope = crate::workspace::state::ProjectScope::from_workspace(&s0);
        let mut ui = Ui::new();
        ui.hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![
                Tab::Workspace(s0),
                Tab::Workspace(s1),
                Tab::Workspace(d0),
                Tab::Workspace(d1),
            ],
            active: Some(0),
        });
        ui.ready = true;
        ui.entries[2].closing_deferred = true;
        ui.entries[3].closing_deferred = true;
        ui.closed = vec![c1, c0];
        ui.closed_restored = vec![Default::default(); 2];
        ui.closed_derived_from = vec![Default::default(); 2];
        ui.closed_pending_deleted.push((scope, "ses_s".into()));
        let snap = ui.snapshot();
        assert!(crate::workspace::encode(&snap).is_ok());
        let surviving_hosted = (0..2)
            .filter(|&i| {
                matches!(&snap.tabs[i], Tab::Workspace(w) if w.drafts.contains_key("ses_s") && w.attachment_drafts.contains("ses_s"))
            })
            .count();
        let deferred_hosted = (2..4)
            .filter(|&i| {
                matches!(&snap.tabs[i], Tab::Workspace(w) if w.drafts.contains_key("ses_s") && w.attachment_drafts.contains("ses_s"))
            })
            .count();
        assert_eq!(
            (surviving_hosted, deferred_hosted),
            (1, 1),
            "61-byte budget must preserve 1 draft on a surviving tab (41 B) and 1 on a deferred tab (20 B)"
        );
    }
}
