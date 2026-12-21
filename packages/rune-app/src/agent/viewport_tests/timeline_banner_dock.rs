use super::{reveal_element, state};
use crate::{State, agent_api::Permission, view};
use rune::{Env, Runtime, edit::TextEdit};

#[test]
fn expanded_dock_with_timeline_banner_keeps_history_and_dock_non_overlapping() {
    for reduced_motion in [false, true] {
        expanded_dock_with_timeline_banner_case(reduced_motion);
    }
}

fn expanded_dock_with_timeline_banner_case(reduced_motion: bool) {
    let mut initial = state();
    initial.messages = (0..150)
        .map(|i| {
            crate::Message {
                usage: None,
                id: format!("row-{i}"),
                role: "user".into(),
                completed: true,
                body: format!("Message {i}"),
                parts: vec![],
            }
            .into()
        })
        .collect();
    {
        let ui = initial.agent.as_mut().unwrap();
        ui.selected = "perm-banner".into();
        ui.permissions.push(Permission {
            session_id: String::new(),
            tool: None,
            diff: None,
            id: "perm-banner".into(),
            action: "edit".into(),
            resources: vec!["/synthetic/banner.rs".into()],
            message: "Pending permission keeping interruption dock mounted.".into(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            detail: None,
            review_v2: false,
        });
        ui.reasons.insert("perm-banner".into(), TextEdit::new(""));
    }
    crate::timeline::tests::set_outline_error(&mut initial, 800.0, false);
    let mut rt = Runtime::new(initial, view, (800.0, 260.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.set_system_reduced_motion(reduced_motion);
    let settle_all = |rt: &mut Runtime<State>| {
        for _ in 0..45 {
            rt.frame(0.016);
        }
    };
    rt.frame(0.0);
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("row-40", -14.0);
    });
    settle_all(&mut rt);
    struct Phase {
        path: String,
        history: [f32; 4],
        rail: [f32; 4],
        dock: [f32; 4],
        banner: Option<([f32; 4], [f32; 4], bool)>,
    }
    let snapshot = |rt: &Runtime<State>| {
        let elements = rt.elements();
        let get = |key: &str| {
            elements
                .iter()
                .find(|node| node.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
        };
        let history = get("history");
        Phase {
            path: history.path.clone(),
            history: history.rect,
            rail: get("timeline").rect,
            dock: get("agent-panel").rect,
            banner: {
                let banners: Vec<_> = elements
                    .iter()
                    .filter(|node| node.key.as_deref() == Some("timeline-outline-retry"))
                    .collect();
                assert!(
                    banners.len() <= 1,
                    "duplicate timeline-outline-retry banners mounted: {}",
                    banners.len()
                );
                banners.into_iter().next().map(|node| {
                    let prefix = format!("{}/", node.path);
                    let children: Vec<_> = elements
                        .iter()
                        .filter(|child| child.path.starts_with(&prefix))
                        .collect();
                    let expected_text = crate::strings::t("history.navigation.outlineUnavailable");
                    let expected_retry = crate::strings::t("messageSection.search.retry");
                    let message_count = children
                        .iter()
                        .filter(|child| {
                            child.role != "button" && child.text.as_deref() == Some(expected_text)
                        })
                        .count();
                    let button_count = children
                        .iter()
                        .filter(|child| {
                            child.role == "button"
                                && (child.label.as_deref() == Some(expected_retry)
                                    || child.text.as_deref() == Some(expected_retry))
                        })
                        .count();
                    let unclipped = node.rect[2] > 0.0
                        && node.rect[3] > 0.0
                        && (node.visible[2] - node.rect[2]).abs() <= 0.5
                        && (node.visible[3] - node.rect[3]).abs() <= 0.5
                        && message_count == 1
                        && button_count == 1
                        && children.iter().all(|child| {
                            child.rect[2] > 0.0
                                && child.rect[3] > 0.0
                                && (child.visible[2] - child.rect[2]).abs() <= 0.5
                                && (child.visible[3] - child.rect[3]).abs() <= 0.5
                        });
                    (node.rect, node.visible, unclipped)
                })
            },
        }
    };
    let find_unclipped_offscreen_rail_button =
        |rt: &Runtime<State>, excluded: &std::collections::HashSet<String>| {
            let elements = rt.elements();
            let history = elements
                .iter()
                .find(|node| node.key.as_deref() == Some("history"))
                .expect("missing history");
            let is_row_in_history = |row: &str| {
                elements.iter().any(|n| {
                    n.key.as_deref() == Some(row)
                        && n.visible[2] > 0.0
                        && n.visible[3] > 0.0
                        && n.rect[1] + n.rect[3] > history.rect[1] + 0.5
                        && n.rect[1] < history.rect[1] + history.rect[3] - 0.5
                })
            };
            elements
                .iter()
                .filter(|node| {
                    node.path.contains("/timeline/")
                        && node.role == "button"
                        && node.rect[2] > 0.0
                        && node.rect[3] > 0.0
                        && (node.visible[2] - node.rect[2]).abs() <= 0.5
                        && (node.visible[3] - node.rect[3]).abs() <= 0.5
                })
                .filter_map(|node| {
                    let key = node.key.as_deref()?;
                    if excluded.contains(key) {
                        return None;
                    }
                    key.split(':')
                        .next()
                        .filter(|row| *row != "row-40" && !is_row_in_history(row))
                        .map(|row| (row.to_string(), node.rect))
                })
                .next()
        };
    let anchor = |rt: &Runtime<State>| {
        let history = rt.presented("history").unwrap().0;
        let row = rt.presented("row-40").unwrap().0;
        row[1] - history[1]
    };
    const TOUCH_TARGET_MIN: f32 = 40.0;
    const RAIL_WIDTH: f32 = 32.0;

    let assert_rail_geometry = |rail: [f32; 4], history: [f32; 4], label: &str| {
        assert!(
            rail[1] <= history[1] + 1.0 && rail[1] + rail[3] >= history[1] + history[3] - 1.0,
            "{label}: full-height rail {rail:?} must span history {history:?} down beside composer"
        );
        assert!(
            (rail[2] - RAIL_WIDTH).abs() <= 0.5,
            "{label}: rail width {} must match {RAIL_WIDTH}",
            rail[2]
        );
        let rtl = rune_theme_codenomad::catalogue::direction(crate::strings::locale()) == "rtl";
        let abuts = if rtl {
            (rail[0] + rail[2] - history[0]).abs() <= 1.0 && rail[0] >= -0.5
        } else {
            (rail[0] - (history[0] + history[2])).abs() <= 1.0 && rail[0] + rail[2] <= 800.5
        };
        assert!(
            abuts,
            "{label}: rail horizontal placement {rail:?} must abut history {history:?} inside viewport (rtl={rtl})"
        );
    };
    let assert_rail_clickable = |rt: &mut Runtime<State>, rail: [f32; 4], label: &str| {
        let offset_before = crate::timeline::tests::rail_scroll_offset(&rt.state);
        let before_visible: std::collections::HashSet<String> = rt
            .elements()
            .into_iter()
            .filter(|n| {
                n.path.contains("/timeline/")
                    && n.role == "button"
                    && n.visible[2] > 0.0
                    && n.visible[3] > 0.0
            })
            .filter_map(|n| n.key)
            .collect();
        let wheel_delta = -(rail[3] + 40.0).max(160.0);
        rt.wheel_xy(
            rail[0] + rail[2] / 2.0,
            rail[1] + rail[3] / 2.0,
            0.0,
            wheel_delta,
        );
        settle_all(rt);
        let offset_after = crate::timeline::tests::rail_scroll_offset(&rt.state);
        assert!(
            offset_after > offset_before + 100.0,
            "{label}: wheeling rail must scroll downward: before={offset_before}, after={offset_after}"
        );
        let elements = rt.elements();
        let mut seen = std::collections::HashSet::new();
        let mut visible_indices = Vec::new();
        for node in elements
            .iter()
            .filter(|n| n.path.contains("/timeline/") && n.role == "button")
        {
            let key = node
                .key
                .as_deref()
                .unwrap_or_else(|| panic!("{label}: rail button missing key"));
            assert!(
                seen.insert(key.to_string()),
                "{label}: duplicate rail marker key {key}"
            );
            let overlap =
                (node.rect[1] + node.rect[3]).min(rail[1] + rail[3]) - node.rect[1].max(rail[1]);
            if overlap > 0.5 {
                assert!(
                    node.visible[2] > 0.0
                        && node.visible[3] > 0.0
                        && (node.visible[2] - node.rect[2]).abs() <= 0.5
                        && (node.visible[3] - overlap).abs() <= 1.0,
                    "{label}: overlapping rail marker {key} unexpectedly clipped: rect={:?}, visible={:?}, rail={rail:?}, overlap={overlap}",
                    node.rect,
                    node.visible
                );
                if let Some(idx) = key
                    .split(':')
                    .next()
                    .and_then(|row| row.strip_prefix("row-"))
                    .and_then(|n| n.parse::<usize>().ok())
                {
                    visible_indices.push(idx);
                }
            }
        }
        visible_indices.sort_unstable();
        assert!(
            visible_indices.len() >= 2,
            "{label}: expected at least 2 visible rail markers for contiguity check: {visible_indices:?}"
        );
        for pair in visible_indices.windows(2) {
            assert_eq!(
                pair[1],
                pair[0] + 1,
                "{label}: gap in visible rail markers: {visible_indices:?}"
            );
        }
        let (target_row, [x, y, w, h]) = find_unclipped_offscreen_rail_button(rt, &before_visible)
            .unwrap_or_else(|| panic!("{label}: missing unclipped off-screen rail button"));
        assert!(
            !before_visible.contains(&format!("{target_row}:User:0:false")),
            "{label}: clicked button {target_row} should have been scrolled into view by wheel"
        );
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        rt.pointer_up(x + w / 2.0, y + h / 2.0);
        settle_all(rt);
        let hist = rt.presented("history").expect("history presented").0;
        let block_key = format!("body-{target_row}");
        let after_block = rt.presented(&block_key).map(|(r, _)| r);
        assert!(
            after_block.is_some_and(|r| r[3] > 0.0 && (r[1] - hist[1]).abs() <= 2.0),
            "{label}: clicking unclipped off-screen rail button {target_row} did not align {block_key} to top of history {hist:?}: after_block={after_block:?}"
        );
        rt.update(|s, tx| {
            crate::timeline::cancel_jump(s);
            tx.instant();
            tx.scroll_key_to("row-40", -14.0);
        });
        settle_all(rt);
    };

    let base = snapshot(&rt);
    let expected_path = base.path;
    let base_history = base.history;
    let base_rail = base.rail;
    let base_dock = base.dock;
    let expected_offset = anchor(&rt);
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
    assert!(
        (expected_offset - (-14.0)).abs() < 1.0,
        "unexpected initial anchor offset: {expected_offset}"
    );
    assert_rail_geometry(base_rail, base_history, "before banner");
    assert!(
        base_history[3] >= TOUCH_TARGET_MIN - 0.5,
        "history must keep touch-target minimum height ({TOUCH_TARGET_MIN}): {base_history:?}"
    );
    assert!(
        base_history[1] + base_history[3] <= base_dock[1] + 0.5 && base_dock[1] < 260.0,
        "history {base_history:?} must sit directly above agent-panel {base_dock:?} without rail inflation"
    );
    assert_rail_clickable(&mut rt, base_rail, "before banner");
    // Discover the first band junction dynamically from rendered band 0 instead of assuming BAND=64.
    let seam = rt
        .elements()
        .iter()
        .filter(|n| n.path.contains("/timeline-bands/0/") && n.role == "button")
        .filter_map(|n| {
            n.key
                .as_deref()?
                .split(':')
                .next()?
                .strip_prefix("row-")?
                .parse::<usize>()
                .ok()
        })
        .max()
        .expect("expected mounted markers in first timeline band");
    rt.update(|_, tx| rune_theme_codenomad::timeline::show_marker(seam, tx));
    settle_all(&mut rt);
    let band_elements = rt.elements();
    let mut band_seen = std::collections::HashSet::new();
    let mut band_visible = Vec::new();
    let mut band_rects = std::collections::HashMap::<usize, [f32; 4]>::new();
    let mut band_parents = std::collections::HashMap::<usize, String>::new();
    for node in band_elements
        .iter()
        .filter(|n| n.path.contains("/timeline/") && n.role == "button")
    {
        let key = node.key.as_deref().expect("band junction button key");
        assert!(
            band_seen.insert(key.to_string()),
            "duplicate key across band seam: {key}"
        );
        let idx = key
            .split(':')
            .next()
            .and_then(|row| row.strip_prefix("row-"))
            .and_then(|n| n.parse::<usize>().ok());
        if let Some(i) = idx {
            band_rects.insert(i, node.rect);
            if let Some((parent, _)) = node.path.rsplit_once('/') {
                band_parents.insert(i, parent.to_string());
            }
        }
        let overlap = (node.rect[1] + node.rect[3]).min(base_rail[1] + base_rail[3])
            - node.rect[1].max(base_rail[1]);
        if overlap > 0.5 {
            assert!(
                node.visible[2] > 0.0
                    && node.visible[3] > 0.0
                    && (node.visible[3] - overlap).abs() <= 1.0,
                "band seam marker {key} unexpectedly clipped: rect={:?}, visible={:?}",
                node.rect,
                node.visible
            );
            if let Some(i) = idx {
                band_visible.push(i);
            }
        }
    }
    band_visible.sort_unstable();
    assert!(
        band_visible.contains(&seam) && band_visible.contains(&(seam + 1)),
        "expected band junction ({seam} and {}) visible together: {band_visible:?}",
        seam + 1
    );
    assert_ne!(
        band_parents.get(&seam),
        band_parents.get(&(seam + 1)),
        "markers {seam} and {} must live in distinct virtual bands: {:?} vs {:?}",
        seam + 1,
        band_parents.get(&seam),
        band_parents.get(&(seam + 1))
    );
    for pair in band_visible.windows(2) {
        assert_eq!(
            pair[1],
            pair[0] + 1,
            "gap across band seam: {band_visible:?}"
        );
    }
    let (r_prev, r_seam, r_next, r_after) = (
        band_rects[&(seam - 1)],
        band_rects[&seam],
        band_rects[&(seam + 1)],
        band_rects[&(seam + 2)],
    );
    let pitch_before = r_seam[1] - r_prev[1];
    let pitch_seam = r_next[1] - r_seam[1];
    let pitch_after = r_after[1] - r_next[1];
    assert!(
        pitch_before > 0.0
            && (pitch_seam - pitch_before).abs() <= 0.5
            && (pitch_after - pitch_before).abs() <= 0.5,
        "band seam spacing must match normal marker pitch: seam={seam}, before={pitch_before}, seam_gap={pitch_seam}, after={pitch_after}"
    );
    rt.update(|s, tx| {
        crate::timeline::cancel_jump(s);
        tx.instant();
        tx.scroll_key_to("row-40", -14.0);
    });
    settle_all(&mut rt);

    rt.update(|s, _| crate::timeline::tests::set_outline_error(s, 800.0, true));
    settle_all(&mut rt);
    let with_banner = snapshot(&rt);
    let (banner, banner_visible, banner_unclipped) =
        with_banner.banner.expect("missing timeline-outline-retry");
    let history = with_banner.history;
    let rail = with_banner.rail;
    let dock = with_banner.dock;
    assert_eq!(with_banner.path, expected_path);
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
    assert!((anchor(&rt) - expected_offset).abs() < 0.5);
    assert!(
        banner_unclipped,
        "banner and descendants must be completely visible without clipping: rect={banner:?}, visible={banner_visible:?}"
    );
    assert!(
        history[3] >= TOUCH_TARGET_MIN - 0.5,
        "history must keep touch-target minimum height ({TOUCH_TARGET_MIN}): {history:?}"
    );
    assert_rail_geometry(rail, history, "with banner");
    assert!(
        banner[1] + banner[3] <= history[1] + 0.5,
        "banner {banner:?} overlapped history {history:?}"
    );
    assert!(
        history[1] + history[3] <= dock[1] + 0.5 && dock[1] < 260.0,
        "history {history:?} overlapped or pushed agent-panel {dock:?}"
    );
    assert!(dock[3] > 0.0, "agent-panel must stay measurable: {dock:?}");
    assert_rail_clickable(&mut rt, rail, "with banner");
    // Also verify the seam entering the final short band (band 1 -> band 2 for 150 markers) while
    // the banner is mounted and compressing the rail viewport.
    let last_seam = (seam + 1) * 2 - 1;
    rt.update(|_, tx| rune_theme_codenomad::timeline::show_marker(last_seam, tx));
    settle_all(&mut rt);
    let short_band_elements = rt.elements();
    let mut short_seen = std::collections::HashSet::new();
    let mut short_visible = Vec::new();
    let mut short_rects = std::collections::HashMap::<usize, [f32; 4]>::new();
    let mut short_parents = std::collections::HashMap::<usize, String>::new();
    for node in short_band_elements
        .iter()
        .filter(|n| n.path.contains("/timeline/") && n.role == "button")
    {
        let key = node.key.as_deref().expect("short band seam button key");
        assert!(
            short_seen.insert(key.to_string()),
            "duplicate key across short band seam: {key}"
        );
        let idx = key
            .split(':')
            .next()
            .and_then(|row| row.strip_prefix("row-"))
            .and_then(|n| n.parse::<usize>().ok());
        if let Some(i) = idx {
            short_rects.insert(i, node.rect);
            if let Some((parent, _)) = node.path.rsplit_once('/') {
                short_parents.insert(i, parent.to_string());
            }
        }
        let overlap =
            (node.rect[1] + node.rect[3]).min(rail[1] + rail[3]) - node.rect[1].max(rail[1]);
        if overlap > 0.5 {
            assert!(
                node.visible[2] > 0.0
                    && node.visible[3] > 0.0
                    && (node.visible[3] - overlap).abs() <= 1.0,
                "short band seam marker {key} unexpectedly clipped under banner: rect={:?}, visible={:?}",
                node.rect,
                node.visible
            );
            if let Some(i) = idx {
                short_visible.push(i);
            }
        }
    }
    short_visible.sort_unstable();
    assert!(
        short_visible.contains(&last_seam) && short_visible.contains(&(last_seam + 1)),
        "expected last short-band seam ({last_seam} and {}) visible under banner: {short_visible:?}",
        last_seam + 1
    );
    assert_ne!(
        short_parents.get(&last_seam),
        short_parents.get(&(last_seam + 1)),
        "markers {last_seam} and {} must live in distinct bands under banner",
        last_seam + 1
    );
    for pair in short_visible.windows(2) {
        assert_eq!(
            pair[1],
            pair[0] + 1,
            "gap across last short-band seam under banner: {short_visible:?}"
        );
    }
    let short_pitch_before = short_rects[&last_seam][1] - short_rects[&(last_seam - 1)][1];
    let short_pitch_seam = short_rects[&(last_seam + 1)][1] - short_rects[&last_seam][1];
    let short_pitch_after = short_rects[&(last_seam + 2)][1] - short_rects[&(last_seam + 1)][1];
    assert!(
        short_pitch_before > 0.0
            && (short_pitch_seam - short_pitch_before).abs() <= 0.5
            && (short_pitch_after - short_pitch_before).abs() <= 0.5,
        "last short-band seam spacing under banner must match marker pitch: before={short_pitch_before}, seam={short_pitch_seam}, after={short_pitch_after}"
    );
    // Also verify the final marker (149) in the tail band under the banner: visible, unclipped,
    // contiguous with marker 148 at the same pitch, and clickable.
    rt.update(|_, tx| rune_theme_codenomad::timeline::show_marker(149, tx));
    settle_all(&mut rt);
    let tail_elements = rt.elements();
    let last_node = tail_elements
        .iter()
        .find(|n| n.key.as_deref() == Some("row-149:User:0:false"))
        .expect("final marker row-149 presented under banner");
    let prev_node = tail_elements
        .iter()
        .find(|n| n.key.as_deref() == Some("row-148:User:0:false"))
        .expect("penultimate marker row-148 presented under banner");
    let last_overlap = (last_node.rect[1] + last_node.rect[3]).min(rail[1] + rail[3])
        - last_node.rect[1].max(rail[1]);
    let tail_pitch = last_node.rect[1] - prev_node.rect[1];
    assert!(
        last_overlap > 0.5
            && last_node.visible[2] > 0.0
            && last_node.visible[3] > 0.0
            && (last_node.visible[3] - last_node.rect[3]).abs() <= 0.5
            && last_node.rect[1] + last_node.rect[3] <= rail[1] + rail[3] + 0.5
            && (tail_pitch - short_pitch_before).abs() <= 0.5,
        "final marker 149 must stay completely visible (unclipped full height) and at marker pitch under banner: rect={:?}, visible={:?}, rail={rail:?}, pitch={tail_pitch}",
        last_node.rect,
        last_node.visible
    );
    let tail_offset_before = crate::timeline::tests::rail_scroll_offset(&rt.state);
    let last_cx = last_node.rect[0] + last_node.rect[2] / 2.0;
    let last_cy = last_node.rect[1] + last_node.rect[3] / 2.0;
    rt.pointer_down(last_cx, last_cy);
    rt.pointer_up(last_cx, last_cy);
    settle_all(&mut rt);
    let row_149 = rt
        .presented("row-149")
        .expect("clicking final marker 149 under banner must mount row-149")
        .0;
    let hist_after_149 = rt.presented("history").expect("history presented").0;
    let row_149_overlap = (row_149[1] + row_149[3]).min(hist_after_149[1] + hist_after_149[3])
        - row_149[1].max(hist_after_149[1]);
    assert!(
        row_149[3] > 0.0 && row_149_overlap >= hist_after_149[3].min(row_149[3]) - 1.0,
        "clicking final marker 149 under banner must scroll row-149 into history viewport: row={row_149:?}, history={hist_after_149:?}, overlap={row_149_overlap}"
    );
    rt.wheel_xy(rail[0] + rail[2] / 2.0, rail[1] + rail[3] / 2.0, 0.0, 160.0);
    settle_all(&mut rt);
    let tail_offset_after = crate::timeline::tests::rail_scroll_offset(&rt.state);
    assert!(
        tail_offset_after < tail_offset_before - 100.0,
        "with banner at tail: wheeling rail upward from marker 149 must scroll: before={tail_offset_before}, after={tail_offset_after}"
    );
    rt.update(|s, tx| {
        crate::timeline::cancel_jump(s);
        tx.instant();
        tx.scroll_key_to("row-40", -14.0);
    });
    settle_all(&mut rt);
    reveal_element(&mut rt, "reason-perm-banner");
    reveal_element(&mut rt, "history");

    rt.update(|s, _| crate::timeline::tests::set_outline_error(s, 800.0, false));
    settle_all(&mut rt);
    let restored = snapshot(&rt);
    assert_eq!(restored.path, expected_path);
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
    assert!((anchor(&rt) - expected_offset).abs() < 0.5);
    assert!(restored.banner.is_none());
    let restored_history = restored.history;
    let restored_rail = restored.rail;
    let restored_dock = restored.dock;
    assert!((restored_history[3] - base_history[3]).abs() < 0.5);
    assert_rail_geometry(restored_rail, restored_history, "after banner");
    assert!(restored_history[1] + restored_history[3] <= restored_dock[1] + 0.5);
    assert_rail_clickable(&mut rt, restored_rail, "after banner");

    reveal_element(&mut rt, "history");
    reveal_element(&mut rt, "reason-perm-banner");

    // Compare geometry of the same dock with a short (2-marker) rail vs the 150-marker rail,
    // both with and without the banner, proving rail markers never inflate history height.
    rt.update(|s, _| {
        s.messages.drain(2..);
        s.revision += 1;
        crate::timeline::structure_changed(s);
    });
    settle_all(&mut rt);
    let short_base = snapshot(&rt);
    assert!(
        (short_base.history[3] - base_history[3]).abs() <= 0.5
            && (short_base.dock[1] - base_dock[1]).abs() <= 0.5,
        "150-marker rail must not inflate history or shift dock vs 2-marker rail: long={base_history:?}/{base_dock:?}, short={:?}/{:?}",
        short_base.history,
        short_base.dock
    );
    rt.update(|s, _| crate::timeline::tests::set_outline_error(s, 800.0, true));
    settle_all(&mut rt);
    let short_banner = snapshot(&rt);
    assert!(
        (short_banner.history[3] - history[3]).abs() <= 0.5
            && (short_banner.dock[1] - dock[1]).abs() <= 0.5,
        "150-marker rail with banner must match 2-marker rail geometry: long={history:?}/{dock:?}, short={:?}/{:?}",
        short_banner.history,
        short_banner.dock
    );

    // Also verify a wrapped multi-line destinationFiltered alert at narrow width (240 px) reserves
    // its full height without clipping or overlapping history / expanded dock.
    // Scope to "en" so shorter CJK translations do not stay single-line at 240 px.
    crate::strings::with_locale("en", || {
        rt.update(|s, _| {
            crate::timeline::tests::set_outline_error(s, 240.0, false);
            crate::timeline::tests::set_filtered_notice(s, true);
        });
        rt.set_viewport((240.0, 260.0), 1.0);
        settle_all(&mut rt);
    });
    let elements = rt.elements();
    let alert = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("timeline-destination-filtered"))
        .expect("missing wrapped timeline-destination-filtered alert");
    let filt_history = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("history"))
        .expect("missing history with filtered alert")
        .rect;
    let filt_dock = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("agent-panel"))
        .expect("missing agent-panel with filtered alert")
        .rect;
    assert!(
        alert.rect[3] > 24.0
            && (alert.visible[2] - alert.rect[2]).abs() <= 0.5
            && (alert.visible[3] - alert.rect[3]).abs() <= 0.5
            && alert.rect[1] + alert.rect[3] <= filt_history[1] + 0.5
            && filt_history[3] >= TOUCH_TARGET_MIN - 0.5
            && filt_history[1] + filt_history[3] <= filt_dock[1] + 0.5,
        "wrapped destinationFiltered alert must reserve full height above history and expanded dock: alert={:?} (visible={:?}), history={filt_history:?}, dock={filt_dock:?}",
        alert.rect,
        alert.visible
    );
}
