use super::*;

#[test]
fn per_tab_draft_cap_preserves_long_active_and_priority_drafts_beyond_24() {
    let mut tab = workspace();
    let active_id = "ses_active_long".to_string();
    let active_text = "A".repeat(12_000);
    let no_session_text = "N".repeat(10_000);
    let recovered_id = format!("{RECOVERED_DRAFT_PREFIX}11111111-2222-4333-8444-555555555555");
    let recovered_text = "R".repeat(8_000);

    tab.active_session_id = Some(active_id.clone());
    tab.drafts.insert(active_id.clone(), active_text.clone());
    tab.drafts
        .insert(NO_SESSION_DRAFT_ID.into(), no_session_text.clone());
    tab.drafts
        .insert(recovered_id.clone(), recovered_text.clone());
    tab.attachment_drafts.insert(active_id.clone());
    tab.attachment_drafts.insert(NO_SESSION_DRAFT_ID.into());
    tab.attachment_drafts.insert(recovered_id.clone());

    for index in 0..MAX_DRAFTS {
        let id = format!("ses_inactive_{index:02}");
        // Make one inactive draft slightly longer than the other inactive drafts so we also verify tie-breaking.
        let text = if index == 5 {
            "x".repeat(400)
        } else {
            format!("short {index}")
        };
        tab.drafts.insert(id.clone(), text);
        tab.attachment_drafts.insert(id);
    }

    assert_eq!(tab.drafts.len(), MAX_DRAFTS + 3);
    assert_eq!(tab.attachment_drafts.len(), MAX_DRAFTS + 3);
    let full = snapshot(tab);
    assert_eq!(encode(&full).unwrap_err(), Error::Limit);

    let (bytes, partial) = encode_for_save(&full).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let [Tab::Workspace(saved)] = decoded.tabs.as_slice() else {
        panic!("expected workspace tab");
    };
    assert_eq!(saved.drafts.len(), MAX_DRAFTS);
    assert_eq!(saved.attachment_drafts.len(), MAX_DRAFTS);
    assert_eq!(saved.drafts.get(&active_id), Some(&active_text));
    assert_eq!(
        saved.drafts.get(NO_SESSION_DRAFT_ID),
        Some(&no_session_text)
    );
    assert_eq!(saved.drafts.get(&recovered_id), Some(&recovered_text));
    assert!(saved.attachment_drafts.contains(&active_id));
    assert!(saved.attachment_drafts.contains(NO_SESSION_DRAFT_ID));
    assert!(saved.attachment_drafts.contains(&recovered_id));
    // Longest non-priority draft was evicted first.
    assert!(!saved.drafts.contains_key("ses_inactive_05"));

    // Even when 24+ recovered drafts exist, active_session_id and __no_session_draft__ stay protected.
    let mut flooded = workspace();
    flooded.active_session_id = Some(active_id.clone());
    flooded
        .drafts
        .insert(active_id.clone(), active_text.clone());
    flooded
        .drafts
        .insert(NO_SESSION_DRAFT_ID.into(), no_session_text.clone());
    for index in 0..MAX_DRAFTS {
        let id = format!("{RECOVERED_DRAFT_PREFIX}00000000-0000-4000-8000-{index:012x}");
        flooded.drafts.insert(id, format!("recovered {index}"));
    }
    let (flood_bytes, flood_partial) = encode_for_save(&snapshot(flooded)).unwrap();
    assert!(flood_partial);
    let flood_decoded = decode(&flood_bytes).unwrap();
    let [Tab::Workspace(flood_saved)] = flood_decoded.tabs.as_slice() else {
        panic!("expected workspace tab");
    };
    assert_eq!(flood_saved.drafts.len(), MAX_DRAFTS);
    assert_eq!(flood_saved.drafts.get(&active_id), Some(&active_text));
    assert_eq!(
        flood_saved.drafts.get(NO_SESSION_DRAFT_ID),
        Some(&no_session_text)
    );
}

#[test]
fn draft_cap_sheds_mixed_bundles_atomically_without_stripping_attachment_markers() {
    use crate::composer::draft_storage::SavedParts;

    let parts = |label: &str| {
        SavedParts::decode(&json!({
            "complete": true,
            "parts": [{"type":"agent","name":label}]
        }))
        .unwrap()
    };

    // 24 priority attachment-only drafts + 1 ordinary mixed draft: the ordinary bundle is shed
    // completely (both text and attachments) so no text ever reopens without its attachment marker.
    let mut mixed = workspace();
    mixed.active_session_id = Some("ses_active_att".into());
    mixed.attachment_drafts.insert("ses_active_att".into());
    mixed
        .attachment_parts
        .insert("ses_active_att".into(), parts("active-agent"));
    mixed.attachment_drafts.insert(NO_SESSION_DRAFT_ID.into());
    mixed
        .attachment_parts
        .insert(NO_SESSION_DRAFT_ID.into(), parts("no-session-agent"));
    for index in 0..(MAX_DRAFTS - 2) {
        let id = format!("{RECOVERED_DRAFT_PREFIX}00000000-0000-4000-8000-{index:012x}");
        mixed.attachment_drafts.insert(id.clone());
        mixed
            .attachment_parts
            .insert(id, parts(&format!("rec-{index}")));
    }
    mixed
        .drafts
        .insert("ses_ordinary_mixed".into(), "has attachment".into());
    mixed.attachment_drafts.insert("ses_ordinary_mixed".into());
    mixed
        .attachment_parts
        .insert("ses_ordinary_mixed".into(), parts("ordinary-agent"));

    let (bytes, partial) = encode_for_save(&snapshot(mixed)).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let [Tab::Workspace(saved)] = decoded.tabs.as_slice() else {
        panic!("expected workspace tab");
    };
    assert_eq!(saved.attachment_drafts.len(), MAX_DRAFTS);
    assert!(!saved.drafts.contains_key("ses_ordinary_mixed"));
    assert!(!saved.attachment_drafts.contains("ses_ordinary_mixed"));
    assert!(!saved.attachment_parts.contains_key("ses_ordinary_mixed"));
    assert_eq!(
        saved.attachment_parts.get("ses_active_att"),
        Some(&parts("active-agent"))
    );
    assert_eq!(
        saved.attachment_parts.get(NO_SESSION_DRAFT_ID),
        Some(&parts("no-session-agent"))
    );

    // Symmetric text-cap direction: 24 priority text drafts + 1 ordinary mixed draft.
    // Evicting the ordinary mixed draft removes text, attachment marker, and parts together.
    let mut text_cap = workspace();
    text_cap.active_session_id = Some("ses_active_txt".into());
    text_cap
        .drafts
        .insert("ses_active_txt".into(), "active".into());
    text_cap
        .drafts
        .insert(NO_SESSION_DRAFT_ID.into(), "no-session".into());
    for index in 0..(MAX_DRAFTS - 2) {
        let id = format!("{RECOVERED_DRAFT_PREFIX}00000000-0000-4000-8000-{index:012x}");
        text_cap.drafts.insert(id, format!("rec {index}"));
    }
    text_cap
        .drafts
        .insert("ses_ordinary_mixed".into(), "text + attachment".into());
    text_cap
        .attachment_drafts
        .insert("ses_ordinary_mixed".into());
    text_cap
        .attachment_parts
        .insert("ses_ordinary_mixed".into(), parts("ordinary-agent"));
    let (bytes, partial) = encode_for_save(&snapshot(text_cap)).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let [Tab::Workspace(saved)] = decoded.tabs.as_slice() else {
        panic!("expected workspace tab");
    };
    assert_eq!(saved.drafts.len(), MAX_DRAFTS);
    assert!(!saved.drafts.contains_key("ses_ordinary_mixed"));
    assert!(!saved.attachment_drafts.contains("ses_ordinary_mixed"));
    assert!(!saved.attachment_parts.contains_key("ses_ordinary_mixed"));
}

#[test]
fn global_text_and_byte_budgets_preserve_distinct_priority_ranks_in_active_tab() {
    use crate::composer::draft_storage::SavedParts;

    // Under global UTF-16 pressure (MAX_STRINGS = 96 KiB), every draft is valid (<= MAX_DRAFT = 32 KiB)
    // and the excess (~300 units) is smaller than active_id (4,500) so a flat tier would sacrifice
    // active_id instead of the larger 32,000-unit __recovered_draft__.
    let mut text_tab = workspace();
    let active_id = "ses_active_small".to_string();
    let recovered_1 = format!("{RECOVERED_DRAFT_PREFIX}12345678-1234-4234-8234-123456789abc");
    let recovered_2 = format!("{RECOVERED_DRAFT_PREFIX}22345678-1234-4234-8234-123456789abc");
    text_tab.active_session_id = Some(active_id.clone());
    text_tab.drafts.insert(active_id.clone(), "a".repeat(4_500));
    text_tab
        .drafts
        .insert(NO_SESSION_DRAFT_ID.into(), "n".repeat(30_000));
    text_tab
        .drafts
        .insert(recovered_1.clone(), "r".repeat(32_000));
    text_tab
        .drafts
        .insert(recovered_2.clone(), "r".repeat(32_000));
    let snap = snapshot(text_tab);
    assert_eq!(encode(&snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected active workspace tab");
    };
    assert_eq!(saved.drafts.get(&active_id).map(String::len), Some(4_500));
    assert_eq!(
        saved.drafts.get(NO_SESSION_DRAFT_ID).map(String::len),
        Some(30_000)
    );
    assert!(
        !saved.drafts.contains_key(&recovered_1) || !saved.drafts.contains_key(&recovered_2),
        "a recovered draft must be shed before active_session_id or __no_session_draft__"
    );
    // Verify original snapshot was not mutated.
    assert!(
        matches!(&snap.tabs[0], Tab::Workspace(orig) if orig.drafts.contains_key(&recovered_1) && orig.drafts.contains_key(&recovered_2))
    );

    // Under global JSON byte pressure (MAX_BYTES = 1 MiB), active_id (120 KiB) is SMALLER than
    // every recovered payload (200/255 KiB) while total exceeds 1 MiB by ~37 KiB, so a flat tier
    // would sacrifice active_id; distinct ranks must keep active_id and __no_session_draft__ intact.
    let pasted = |kb: usize| {
        SavedParts::decode(&json!({
            "complete": true,
            "parts": [
                {"type":"pasted","id":"1","text":"p".repeat(kb * 1024)},
                {"type":"agent","name":"reviewer"}
            ]
        }))
        .unwrap()
    };
    let recovered_3 = format!("{RECOVERED_DRAFT_PREFIX}32345678-1234-4234-8234-123456789abc");
    let mut byte_tab = workspace();
    byte_tab.active_session_id = Some(active_id.clone());
    for (id, kb) in [
        (active_id.clone(), 120),
        (NO_SESSION_DRAFT_ID.to_string(), 255),
        (recovered_1.clone(), 255),
        (recovered_2.clone(), 255),
        (recovered_3.clone(), 200),
    ] {
        byte_tab.drafts.insert(id.clone(), "[pasted #1]".into());
        byte_tab.attachment_drafts.insert(id.clone());
        byte_tab.attachment_parts.insert(id, pasted(kb));
    }
    let byte_snap = snapshot(byte_tab);
    assert_eq!(encode(&byte_snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&byte_snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let [Tab::Workspace(saved)] = decoded.tabs.as_slice() else {
        panic!("expected workspace tab");
    };
    assert_eq!(saved.attachment_parts.get(&active_id), Some(&pasted(120)));
    assert_eq!(
        saved.attachment_parts.get(NO_SESSION_DRAFT_ID),
        Some(&pasted(255))
    );
    assert_ne!(
        saved.attachment_parts.get(&recovered_3),
        Some(&pasted(200)),
        "recovered payload must be trimmed before smaller active_session_id payload"
    );
    assert!(saved.attachment_drafts.contains(&recovered_3));

    // When shedding recovered drafts alone cannot satisfy UTF-16 budget, __no_session_draft__
    // (tier 5, larger) MUST yield before active_session_id (tier 6, smaller).
    let mut tier_tabs = Vec::new();
    let mut active_tab = workspace();
    active_tab.active_session_id = Some(active_id.clone());
    active_tab
        .drafts
        .insert(active_id.clone(), "a".repeat(20_000));
    active_tab
        .drafts
        .insert(NO_SESSION_DRAFT_ID.into(), "n".repeat(32_000));
    active_tab
        .drafts
        .insert(recovered_1.clone(), "r".repeat(10_000));
    tier_tabs.push(Tab::Workspace(active_tab));
    for i in 0..14 {
        let mut filler = workspace();
        filler.folder = format!("/f{i}/{}", "x".repeat(3_990));
        tier_tabs.push(Tab::Workspace(filler));
    }
    let tier_snap = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: tier_tabs,
        active: Some(0),
    };
    assert_eq!(encode(&tier_snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&tier_snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected active workspace tab");
    };
    assert_eq!(
        saved.drafts.get(&active_id).map(String::len),
        Some(20_000),
        "active_session_id must survive when __no_session_draft__ can yield"
    );
    assert!(
        !saved.drafts.contains_key(NO_SESSION_DRAFT_ID),
        "__no_session_draft__ must yield before smaller active_session_id under UTF-16 pressure"
    );

    // Same distinction under global JSON byte pressure: escaped text fills ~576 KB of
    // non-sheddable bytes while recovered_1 (40 KiB) cannot cover ~55 KiB excess, so
    // __no_session_draft__ (255 KiB) must yield before smaller active_session_id (220 KiB).
    let mut byte_tier_tabs = Vec::new();
    let mut active_byte_tab = workspace();
    active_byte_tab.active_session_id = Some(active_id.clone());
    for (id, kb) in [
        (active_id.clone(), 220),
        (NO_SESSION_DRAFT_ID.to_string(), 255),
        (recovered_1.clone(), 40),
    ] {
        active_byte_tab
            .drafts
            .insert(id.clone(), "[pasted #1]".into());
        active_byte_tab.attachment_drafts.insert(id.clone());
        active_byte_tab.attachment_parts.insert(id, pasted(kb));
    }
    byte_tier_tabs.push(Tab::Workspace(active_byte_tab));
    for i in 0..3 {
        let mut filler = workspace();
        filler.folder = format!("/byte-filler-{i}");
        filler
            .drafts
            .insert(format!("pad_{i}"), "\u{0001}".repeat(31_500));
        byte_tier_tabs.push(Tab::Workspace(filler));
    }
    let byte_tier_snap = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: byte_tier_tabs,
        active: Some(0),
    };
    assert_eq!(encode(&byte_tier_snap), Err(Error::Limit));
    let (bytes, partial) = encode_for_save(&byte_tier_snap).unwrap();
    assert!(partial);
    let decoded = decode(&bytes).unwrap();
    let Tab::Workspace(saved) = &decoded.tabs[0] else {
        panic!("expected active workspace tab");
    };
    assert_eq!(
        saved.attachment_parts.get(&active_id),
        Some(&pasted(220)),
        "active_session_id payload must survive when __no_session_draft__ can yield"
    );
    assert_ne!(
        saved.attachment_parts.get(NO_SESSION_DRAFT_ID),
        Some(&pasted(255)),
        "__no_session_draft__ payload must yield before smaller active_session_id payload"
    );
}
