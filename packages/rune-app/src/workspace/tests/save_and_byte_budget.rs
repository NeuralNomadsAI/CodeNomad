use super::*;

#[test]
fn saving_preserves_valid_siblings_of_an_invalid_tab() {
    let mut broken = workspace();
    broken
        .drafts
        .insert("ses_bad".into(), "X".repeat(MAX_DRAFT + 1));
    broken
        .drafts
        .insert("ses_sibling".into(), "same tab survives".into());
    let mut good = workspace();
    good.occurrence = 1;
    good.drafts
        .insert("ses_ok".into(), "saved independently".into());
    let snapshot = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(broken), Tab::Workspace(good.clone())],
        active: Some(1),
    };
    assert!(encode(&snapshot).is_err());
    let (bytes, partial) = encode_for_save(&snapshot).unwrap();
    assert!(partial);
    let saved = decode(&bytes).unwrap();
    assert!(matches!(&saved.tabs[0], Tab::Workspace(tab)
        if tab.drafts.len() == 1 && tab.drafts["ses_sibling"] == "same tab survives"));
    assert_eq!(saved.tabs[1], Tab::Workspace(good));
    assert!(
        matches!(&snapshot.tabs[0], Tab::Workspace(tab) if tab.drafts["ses_bad"].len() > MAX_DRAFT)
    );
}

#[test]
fn a_live_paste_bigger_than_the_snapshot_keeps_its_incomplete_marker_on_disk() {
    let key = "ses_large";
    let mut tab = workspace();
    tab.active_session_id = Some(key.into());
    tab.drafts
        .insert(key.into(), "[pasted #1] @reviewer".into());
    tab.attachment_drafts.insert(key.into());
    tab.attachment_parts.insert(
        key.into(),
        SavedParts::decode(&json!({
            "complete": true,
            "parts": [
                {"type":"pasted","id":"1","text":"\"".repeat(MAX_BYTES / 2)},
                {"type":"agent","name":"reviewer"}
            ]
        }))
        .unwrap(),
    );
    let live = snapshot(tab);
    let (bytes, partial) = encode_for_save(&live).unwrap();
    assert!(partial);
    let saved = decode(&bytes).unwrap();
    let ([Tab::Workspace(live)], [Tab::Workspace(saved)]) =
        (live.tabs.as_slice(), saved.tabs.as_slice())
    else {
        panic!("one live workspace");
    };
    assert_eq!(saved.drafts[key], live.drafts[key]);
    assert!(saved.attachment_drafts.contains(key));
    let (draft, missing) = saved.attachment_parts[key].restore();
    assert!(missing);
    assert_eq!(
        draft.attachments,
        [crate::composer::draft::Attachment::Agent("reviewer".into())]
    );
    assert!(!live.attachment_parts[key].restore().1);
}

#[test]
fn byte_budget_keeps_the_active_draft_and_sheds_the_smallest_sufficient_payload() {
    use crate::composer::draft_storage::SavedParts;
    let mut tab = workspace();
    tab.active_session_id = Some("ses_3".into());
    for (index, size) in [255, 255, 255, 255, 8].into_iter().enumerate() {
        let id = format!("ses_{index}");
        tab.drafts.insert(id.clone(), "[pasted #1]".into());
        tab.attachment_drafts.insert(id.clone());
        tab.attachment_parts.insert(
            id,
            SavedParts::decode(&json!({
                "complete": true,
                "parts": [
                    {"type":"pasted","id":"1","text":"p".repeat(size * 1024)},
                    {"type":"agent","name":"reviewer"}
                ]
            }))
            .unwrap(),
        );
    }
    tab.drafts
        .insert("ses_unrelated".into(), "untouched".into());
    let full = snapshot(tab.clone());
    assert_eq!(encode(&full).unwrap_err(), Error::Limit);
    let (bytes, partial) = encode_for_save(&full).unwrap();
    assert!(partial);
    let saved = decode(&bytes).unwrap();
    let [Tab::Workspace(saved_tab)] = saved.tabs.as_slice() else {
        panic!("one live tab")
    };
    assert_eq!(saved.active, full.active);
    assert_eq!(saved_tab.active_session_id, tab.active_session_id);
    assert_eq!(saved_tab.drafts, tab.drafts);
    assert_eq!(saved_tab.attachment_drafts, tab.attachment_drafts);
    let degraded = saved_tab
        .attachment_parts
        .iter()
        .filter(|(id, parts)| **parts != tab.attachment_parts[*id])
        .collect::<Vec<_>>();
    let [(id, degraded)] = degraded.as_slice() else {
        panic!("one degraded draft")
    };
    assert_eq!(id.as_str(), "ses_4");
    let (parts, incomplete) = degraded.restore();
    assert!(incomplete);
    assert_eq!(
        parts.attachments,
        [crate::composer::draft::Attachment::Agent("reviewer".into())]
    );
    assert_eq!(encode(&saved).unwrap(), bytes);

    let mut prefers_small = tab.clone();
    prefers_small.active_session_id = Some("ses_4".into());
    let (reserved, partial) = encode_for_save(&snapshot(prefers_small)).unwrap();
    assert!(partial);
    let reopened = decode(&reserved).unwrap();
    let [Tab::Workspace(reopened)] = reopened.tabs.as_slice() else {
        panic!("one live tab")
    };
    assert_eq!(
        reopened.attachment_parts["ses_4"],
        tab.attachment_parts["ses_4"]
    );

    #[cfg(not(target_arch = "wasm32"))]
    {
        let root = std::env::temp_dir().join(codenomad_client::http::client_id().unwrap());
        let store =
            crate::platform::block_on(crate::platform::storage::Store::open(root.clone())).unwrap();
        let mut persistence = super::super::persistence::Persistence::new();
        persistence.store = Some(store.clone());
        assert!(
            !persistence.flush(&full),
            "partial writes are not a complete close"
        );
        assert_eq!(
            crate::platform::block_on(store.load()).unwrap().unwrap(),
            bytes
        );
        drop((persistence, store));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn project_names_drop_before_drafts_and_never_block_restore_or_save() {
    // 1. Solid-valid 300-unit name survives decode, while malformed or >4096-unit names
    // drop only the optional projectName without rejecting tabs or drafts.
    let mut base_tab = workspace();
    base_tab.drafts.insert("ses_keep".into(), "keep me".into());
    let mut raw = value(&snapshot(base_tab));
    let long_solid = "n".repeat(300);
    raw["session"]["tabs"][0]["projectName"] = json!(long_solid);
    let restored = from_value(&raw).expect("300-unit Solid projectName restores");
    match &restored.tabs[0] {
        Tab::Workspace(w) => {
            assert_eq!(w.project_name.as_deref(), Some(long_solid.as_str()));
            assert_eq!(
                w.drafts.get("ses_keep").map(String::as_str),
                Some("keep me")
            );
        }
        other => panic!("expected workspace tab, got {other:?}"),
    }
    for bad in [
        json!("bad\nname"),
        json!("a".repeat(MAX_PROJECT_NAME + 1)),
        json!(42),
    ] {
        let mut mutated = raw.clone();
        mutated["session"]["tabs"][0]["projectName"] = bad;
        let decoded = from_value(&mutated).expect("bad optional projectName does not fail restore");
        match &decoded.tabs[0] {
            Tab::Workspace(w) => {
                assert_eq!(w.project_name, None);
                assert_eq!(
                    w.drafts.get("ses_keep").map(String::as_str),
                    Some("keep me")
                );
            }
            other => panic!("expected workspace tab, got {other:?}"),
        }
    }

    // 2. Near MAX_STRINGS, encode_for_save drops optional project names before evicting drafts.
    let mut tab_a = workspace();
    tab_a.project_name = Some("x".repeat(4000));
    tab_a.drafts.insert("s1".into(), "d".repeat(MAX_DRAFT));
    tab_a.drafts.insert("s2".into(), "d".repeat(MAX_DRAFT));
    let mut tab_b = workspace();
    tab_b.occurrence = 1;
    tab_b.project_name = Some("y".repeat(4000));
    tab_b
        .drafts
        .insert("s3".into(), "d".repeat(MAX_DRAFT - 1024));
    let near_limit = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(tab_a), Tab::Workspace(tab_b)],
        active: Some(0),
    };
    let (bytes, degraded) =
        save_snapshot::encode_for_save(&near_limit).expect("save succeeds by dropping names first");
    assert!(degraded);
    let saved = decode(&bytes).expect("saved snapshot decodes");
    let total_drafts: usize = saved
        .tabs
        .iter()
        .map(|tab| match tab {
            Tab::Workspace(w) => w.drafts.len(),
            Tab::Blank | Tab::SideCar(_) => 0,
        })
        .sum();
    assert_eq!(
        total_drafts, 3,
        "optional project names must never evict drafts"
    );

    // 3. Many tabs with max-size project names and zero drafts never fail encode_for_save or decode.
    let tabs: Vec<Tab> = (0..26)
        .map(|i| {
            let mut w = workspace();
            w.occurrence = i;
            w.project_name = Some("z".repeat(MAX_PROJECT_NAME));
            Tab::Workspace(w)
        })
        .collect();
    let many_names = Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs,
        active: Some(0),
    };
    let (saved_bytes, _) =
        save_snapshot::encode_for_save(&many_names).expect("project names alone never fail save");
    let decoded = decode(&saved_bytes).expect("saved snapshot decodes");
    assert_eq!(decoded.tabs.len(), 26);
    assert!(
        decoded
            .tabs
            .iter()
            .all(|tab| matches!(tab, Tab::Workspace(_))),
        "no workspace tab should be degraded to Tab::Blank"
    );

    // 4. Untrimmed padded projectName (>4096 raw units) normalizes instead of turning tab into Blank.
    let mut padded = workspace();
    padded.project_name = Some(format!("{}x", " ".repeat(MAX_PROJECT_NAME)));
    padded.drafts.insert("ses_pad".into(), "keep draft".into());
    let (padded_bytes, _) =
        save_snapshot::encode_for_save(&snapshot(padded)).expect("padded name normalizes");
    let padded_decoded = decode(&padded_bytes).expect("padded snapshot decodes");
    match &padded_decoded.tabs[0] {
        Tab::Workspace(w) => {
            assert_eq!(w.project_name.as_deref(), Some("x"));
            assert_eq!(
                w.drafts.get("ses_pad").map(String::as_str),
                Some("keep draft")
            );
        }
        other => panic!("padded projectName must never blank tab, got {other:?}"),
    }

    // 5. Over MAX_BYTES (1 MiB JSON cap), fit_parts drops optional project names before trimming
    // pasted text from draft attachments.
    use crate::composer::draft_storage::SavedParts;
    let mut heavy_tab = workspace();
    heavy_tab.project_name = Some("p".repeat(MAX_PROJECT_NAME));
    for (index, size) in [255, 255, 255, 255].into_iter().enumerate() {
        let id = format!("ses_heavy_{index}");
        heavy_tab.drafts.insert(id.clone(), "[pasted #1]".into());
        heavy_tab.attachment_drafts.insert(id.clone());
        heavy_tab.attachment_parts.insert(
            id,
            SavedParts::decode(&json!({
                "complete": true,
                "parts": [
                    {"type":"pasted","id":"1","text":"x".repeat(size * 1024)}
                ]
            }))
            .unwrap(),
        );
    }
    let heavy_snap = snapshot(heavy_tab.clone());
    // With 4 × 255 KiB pastes (~1020 KiB) + 4 KiB projectName (> 1024 KiB), encode hits Limit.
    assert_eq!(encode(&heavy_snap).unwrap_err(), Error::Limit);
    let (heavy_bytes, degraded) =
        save_snapshot::encode_for_save(&heavy_snap).expect("drops name before paste");
    assert!(degraded);
    let heavy_saved = decode(&heavy_bytes).expect("heavy snapshot decodes");
    match &heavy_saved.tabs[0] {
        Tab::Workspace(w) => {
            assert_eq!(
                w.project_name, None,
                "optional projectName dropped for byte cap"
            );
            assert_eq!(
                w.attachment_parts, heavy_tab.attachment_parts,
                "draft pasted text must survive when dropping projectName suffices"
            );
        }
        other => panic!("expected workspace tab, got {other:?}"),
    }
}
