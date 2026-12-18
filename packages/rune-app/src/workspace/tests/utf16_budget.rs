use super::*;

#[test]
fn utf16_budget_sheds_attachment_only_markers_before_priority_text_and_without_limit_error() {
    // 1. Ordinary attachment-only markers absorb a small UTF-16 overflow so priority active text survives.
    let mut tabs = Vec::new();
    let mut tab = workspace();
    tab.active_session_id = Some("ses_active".into());
    tab.drafts.insert("ses_active".into(), "a".repeat(26_000));
    tab.attachment_drafts
        .insert("ses_ordinary_attachment_only_marker_with_long_id_01".into());
    tab.attachment_drafts
        .insert("ses_ordinary_attachment_only_marker_with_long_id_02".into());
    tabs.push(Tab::Workspace(tab));
    // Fill remaining UTF-16 budget with non-sheddable folder paths so total exceeds MAX_STRINGS (98_304) by ~57 units
    // (smaller than the two 51-unit ordinary attachment-only markers).
    for i in 0..18 {
        let mut filler = workspace();
        filler.folder = format!("/m{i:02}/{}", "p".repeat(4_008));
        tabs.push(Tab::Workspace(filler));
    }
    let snap = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs,
        active: Some(0),
    };
    assert_eq!(encode(&snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert_eq!(
        saved.drafts.get("ses_active").map(String::len),
        Some(26_000),
        "priority active text must survive when ordinary attachment-only markers cover UTF-16 excess"
    );
    assert!(saved.attachment_drafts.len() < 2);

    // 2. Attachment-only UTF-16 overflow (zero text drafts) sheds attachment markers instead of returning Limit.
    let mut marker_only_tabs = Vec::new();
    let mut marker_tab = workspace();
    marker_tab.active_session_id = Some("ses_keep".into());
    marker_tab.attachment_drafts.insert("ses_keep".into());
    for i in 0..10 {
        marker_tab
            .attachment_drafts
            .insert(format!("ses_drop_marker_{i:02}_{}", "k".repeat(120)));
    }
    marker_only_tabs.push(Tab::Workspace(marker_tab));
    for i in 0..24 {
        let mut filler = workspace();
        filler.folder = format!("/n{i:02}/{}", "q".repeat(4_080));
        marker_only_tabs.push(Tab::Workspace(filler));
    }
    let marker_snap = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: marker_only_tabs,
        active: Some(0),
    };
    assert_eq!(encode(&marker_snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&marker_snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert!(saved.attachment_drafts.contains("ses_keep"));
    assert!(saved.attachment_drafts.len() < 11);

    // 3. Ordinary mixed bundle (100-unit key + 1-unit text + 100-unit attachment key = 201 units)
    // must be shed as a whole bundle at tier 0 before escalating to sacrifice active_session_id text.
    let mut mixed_tabs = Vec::new();
    let mut mixed_tab = workspace();
    mixed_tab.active_session_id = Some("ses_active_mixed_keep".into());
    mixed_tab
        .drafts
        .insert("ses_active_mixed_keep".into(), "a".repeat(26_000));
    let long_ord = format!("ses_ord_{}", "x".repeat(92));
    assert_eq!(long_ord.len(), 100);
    mixed_tab.drafts.insert(long_ord.clone(), "z".into());
    mixed_tab.attachment_drafts.insert(long_ord.clone());
    mixed_tabs.push(Tab::Workspace(mixed_tab));
    // Fill non-sheddable folders so total exceeds MAX_STRINGS (98_304) by ~150 units:
    // tab0 = "/repo"(5) + active_id(21) + active_key(21) + 26_000 + 100 + 1 + 100 = 26_248.
    // 18 * (5 + 4_006) = 72_198 -> total = 98_446 -> excess = 142 (101 < 142 <= 201).
    for i in 0..18 {
        let mut filler = workspace();
        filler.folder = format!("/x{i:02}/{}", "m".repeat(4_006));
        mixed_tabs.push(Tab::Workspace(filler));
    }
    let mixed_snap = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: mixed_tabs,
        active: Some(0),
    };
    assert_eq!(encode(&mixed_snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&mixed_snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert_eq!(
        saved.drafts.get("ses_active_mixed_keep").map(String::len),
        Some(26_000),
        "active text must survive when tier-0 whole mixed bundle covers the UTF-16 overflow"
    );
    assert!(!saved.drafts.contains_key(&long_ord));
    assert!(!saved.attachment_drafts.contains(&long_ord));

    // 4. Within one priority tier, downgrading mixed bundles is decided per draft:
    // two ordinary mixed drafts (100-unit key + 10-unit text + 100-unit marker = 210 whole / 110 text-only)
    // with ~300 excess must drop ONE whole bundle and ONLY the text of the other (320 freed),
    // preserving the second draft's attachment marker instead of dropping both markers.
    let mut pair_tabs = Vec::new();
    let mut pair_tab = workspace();
    pair_tab.active_session_id = Some("ses_pair_keep".into());
    pair_tab
        .drafts
        .insert("ses_pair_keep".into(), "a".repeat(25_700));
    let ord_1 = format!("ses_pair_1_{}", "y".repeat(89));
    let ord_2 = format!("ses_pair_2_{}", "z".repeat(89));
    assert_eq!(ord_1.len(), 100);
    assert_eq!(ord_2.len(), 100);
    for id in [&ord_1, &ord_2] {
        pair_tab.drafts.insert(id.clone(), "t".repeat(10));
        pair_tab.attachment_drafts.insert(id.clone());
    }
    pair_tabs.push(Tab::Workspace(pair_tab));
    // tab0 = "/repo"(5) + active_id(13) + active_key(13) + 25_700 + 2 * (100 + 10 + 100) = 26_151.
    // 18 * (5 + 4_020) = 72_450 -> total = 98_601 -> excess = 98_601 - 98_304 = 297 (220 < 297 <= 320).
    for i in 0..18 {
        let mut filler = workspace();
        filler.folder = format!("/y{i:02}/{}", "m".repeat(4_020));
        pair_tabs.push(Tab::Workspace(filler));
    }
    let pair_snap = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: pair_tabs,
        active: Some(0),
    };
    assert_eq!(encode(&pair_snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&pair_snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert_eq!(
        saved.drafts.get("ses_pair_keep").map(String::len),
        Some(25_700)
    );
    assert!(!saved.drafts.contains_key(&ord_1));
    assert!(!saved.drafts.contains_key(&ord_2));
    assert_eq!(
        saved.attachment_drafts.len(),
        1,
        "exactly one mixed draft must retain its attachment marker when 320 units cover 297 excess"
    );

    // 5. Exact 3-choice DP compares Keep / TextOnly / WholeBundle per draft:
    // three mixed drafts with (text_only / whole) costs (60/110), (100/195), (200/390)
    // and excess = 480 must keep draft 1 completely, shed text-only of draft 2 (100), and
    // shed draft 3 whole (390) -> 490 freed, preserving 2 of 3 attachment markers (instead of
    // dropping two whole bundles for 500 and losing 2 markers).
    let mut tri_tabs = Vec::new();
    let mut tri_tab = workspace();
    tri_tab.active_session_id = Some("ses_tri_keep".into());
    tri_tab
        .drafts
        .insert("ses_tri_keep".into(), "a".repeat(25_400));
    let tri_1 = format!("ses_t1_{}", "a".repeat(43)); // 50 units
    let tri_2 = format!("ses_t2_{}", "b".repeat(88)); // 95 units
    let tri_3 = format!("ses_t3_{}", "c".repeat(183)); // 190 units
    assert_eq!((tri_1.len(), tri_2.len(), tri_3.len()), (50, 95, 190));
    tri_tab.drafts.insert(tri_1.clone(), "x".repeat(10)); // text_only = 60, whole = 110
    tri_tab.attachment_drafts.insert(tri_1.clone());
    tri_tab.drafts.insert(tri_2.clone(), "y".repeat(5)); // text_only = 100, whole = 195
    tri_tab.attachment_drafts.insert(tri_2.clone());
    tri_tab.drafts.insert(tri_3.clone(), "z".repeat(10)); // text_only = 200, whole = 390
    tri_tab.attachment_drafts.insert(tri_3.clone());
    tri_tabs.push(Tab::Workspace(tri_tab));
    // tab0 = "/repo"(5) + active_id(12) + active_key(12) + 25_400 + 110 + 195 + 390 = 26_124.
    // 18 * (5 + 4_031) = 72_648 -> total = 98_772 -> excess = 98_772 - 98_304 = 468 (or 480 with 25_412).
    for i in 0..18 {
        let mut filler = workspace();
        filler.folder = format!("/z{i:02}/{}", "m".repeat(4_031));
        tri_tabs.push(Tab::Workspace(filler));
    }
    if let Tab::Workspace(t0) = &mut tri_tabs[0] {
        t0.drafts.insert("ses_tri_keep".into(), "a".repeat(25_412)); // excess = 480 exact!
    }
    let tri_snap = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: tri_tabs,
        active: Some(0),
    };
    assert_eq!(encode(&tri_snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&tri_snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert_eq!(
        saved.drafts.get("ses_tri_keep").map(String::len),
        Some(25_412)
    );
    assert_eq!(saved.drafts.get(&tri_1).map(String::len), Some(10));
    assert!(saved.attachment_drafts.contains(&tri_1));
    assert!(!saved.drafts.contains_key(&tri_2));
    assert!(
        saved.attachment_drafts.contains(&tri_2),
        "draft 2 must shed text-only to preserve its attachment marker (490 freed >= 480)"
    );
    assert!(!saved.drafts.contains_key(&tri_3));
    assert!(!saved.attachment_drafts.contains(&tri_3));

    // 6. Cross-tier mixed drafts (tier 0: 101/201, tier 4 recovered: 120/175) with
    // excess = 209 (201 < 209 <= 101 + 120) must shed text from both and preserve BOTH markers.
    let mut cross_tabs = Vec::new();
    let mut cross_tab = workspace();
    cross_tab.active_session_id = Some("ses_xkeep".into());
    cross_tab
        .drafts
        .insert("ses_xkeep".into(), "a".repeat(25_700));
    let ord_mix = format!("ses_ord_{}", "x".repeat(92));
    let rec_mix = format!("{RECOVERED_DRAFT_PREFIX}00000000-1234-4234-8234-123456789abc");
    assert_eq!((ord_mix.len(), rec_mix.len()), (100, 55));
    cross_tab.drafts.insert(ord_mix.clone(), "a".into());
    cross_tab.attachment_drafts.insert(ord_mix.clone());
    cross_tab.drafts.insert(rec_mix.clone(), "b".repeat(65));
    cross_tab.attachment_drafts.insert(rec_mix.clone());
    cross_tabs.push(Tab::Workspace(cross_tab));
    for i in 0..18 {
        let mut filler = workspace();
        filler.folder = format!("/u{i:02}/{}", "m".repeat(4_018));
        cross_tabs.push(Tab::Workspace(filler));
    }
    let cross_snap = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: cross_tabs,
        active: Some(0),
    };
    assert_eq!(encode(&cross_snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&cross_snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert!(!saved.drafts.contains_key(&ord_mix));
    assert!(!saved.drafts.contains_key(&rec_mix));
    assert!(saved.attachment_drafts.contains(&ord_mix));
    assert!(saved.attachment_drafts.contains(&rec_mix));

    // 7. At the same tier, two standalone attachment-only markers (50 each) beat one
    // mixed marker (100) under keep_budget = 100, retaining 2 markers instead of 1.
    let mut stand_tabs = Vec::new();
    let mut stand_tab = workspace();
    stand_tab.active_session_id = Some("ses_skeep".into());
    stand_tab
        .drafts
        .insert("ses_skeep".into(), "a".repeat(25_713));
    let mix_1 = format!("ses_m1_{}", "a".repeat(93));
    let mix_2 = format!("ses_m2_{}", "b".repeat(93));
    let att_1 = format!("ses_a1_{}", "c".repeat(43));
    let att_2 = format!("ses_a2_{}", "d".repeat(43));
    assert_eq!(
        (mix_1.len(), mix_2.len(), att_1.len(), att_2.len()),
        (100, 100, 50, 50)
    );
    for id in [&mix_1, &mix_2] {
        stand_tab.drafts.insert(id.clone(), "x".repeat(5));
        stand_tab.attachment_drafts.insert(id.clone());
    }
    for id in [&att_1, &att_2] {
        stand_tab.attachment_drafts.insert(id.clone());
    }
    stand_tabs.push(Tab::Workspace(stand_tab));
    for i in 0..18 {
        let mut filler = workspace();
        filler.folder = format!("/v{i:02}/{}", "m".repeat(4_021));
        stand_tabs.push(Tab::Workspace(filler));
    }
    let stand_snap = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: stand_tabs,
        active: Some(0),
    };
    assert_eq!(encode(&stand_snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&stand_snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected workspace tab");
    };
    assert!(saved.attachment_drafts.contains(&att_1));
    assert!(saved.attachment_drafts.contains(&att_2));
    assert!(!saved.attachment_drafts.contains(&mix_1));
    assert!(!saved.attachment_drafts.contains(&mix_2));
}
